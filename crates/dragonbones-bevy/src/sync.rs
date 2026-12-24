use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::sprite_render::MeshMaterial2d;
use dragonbones_core::armature::{Armature, ArmatureIdx, Slot};

use crate::blend::DragonBonesBlend;
use crate::hash::{armature_pose_hash, slot_visual_hash};
use crate::material::{DragonBonesMaterial, DragonBonesMaterials, MaterialKey};
use crate::math::{
    matrix_to_affine3a, slot_color, slot_color_offset, slot_z, write_global_transform,
};
use crate::render::{
    DragonBonesSlotVisual, SlotRenderKind, apply_vertex_color, build_slot_visual, slot_deform,
    update_surface_positions, update_unskinned_positions, update_weighted_positions,
};
use crate::runtime::{
    ArmatureBinding, DragonBonesAttachmentStatus, DragonBonesBoneAttachment,
    DragonBonesChildArmature, DragonBonesInstance, DragonBonesRuntime, DragonBonesSlot,
    DragonBonesSyncConfig,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotSync {
    Clean,
    // Propagation, sorting or visibility changed without a new local pose.
    TransformOnly,
    Full,
}

/// Frame-local lookups indexed by Core's arena. Keep capacity across frames,
/// but clear only live entries even after a large scene has been unloaded.
#[derive(Default)]
pub(crate) struct SyncScratch {
    child_links: Vec<(ArmatureIdx, DragonBonesChildArmature)>,
    resolved: Vec<Option<(Affine3A, bool)>>,
    slot_sync: Vec<SlotSync>,
    touched: Vec<usize>,
}

impl SyncScratch {
    fn begin_frame(&mut self, len: usize) {
        self.child_links.clear();
        // Clear before truncating. Arena indices may be reused by new entities.
        for i in self.touched.drain(..) {
            self.resolved[i] = None;
            self.slot_sync[i] = SlotSync::Clean;
        }
        self.resolved.resize(len, None);
        self.slot_sync.resize(len, SlotSync::Clean);
    }
}

fn slot_visible(armature: &Armature, slot: &Slot) -> bool {
    slot.visible
        && slot.display.is_some()
        && armature
            .bones
            .get(slot.parent.index())
            .is_some_and(|bone| bone.visible)
}

fn slot_world(root: Affine3A, slot: &Slot, local: bool) -> Affine3A {
    let mut world = if local {
        root * matrix_to_affine3a(&slot.base.global_transform_matrix, 0.0)
    } else {
        root
    };
    world.translation.z = root.translation.z + slot_z(slot.draw_rank);
    world
}

/// Runs after transform propagation and before visibility checks. The effective
/// root includes the top-level sorting offset, so a change in sorting reaches
/// both the dirty check and every descendant without modifying the game root.
/// Visible slots inherit visibility through Bevy's hierarchy.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn sync_dragonbones(
    mut scratch: Local<SyncScratch>,
    config: Res<DragonBonesSyncConfig>,
    sorting: Res<crate::runtime::DragonBonesSorting>,
    mut runtime: NonSendMut<DragonBonesRuntime>,
    mut roots: Query<
        (
            Entity,
            &DragonBonesInstance,
            &mut GlobalTransform,
            &mut Visibility,
            Option<&DragonBonesChildArmature>,
        ),
        Without<DragonBonesSlot>,
    >,
    mut slots: Query<(
        Entity,
        Ref<ChildOf>,
        Ref<DragonBonesSlot>,
        &mut GlobalTransform,
        &mut Visibility,
        &mut Mesh2d,
        &mut MeshMaterial2d<DragonBonesMaterial>,
        &mut DragonBonesSlotVisual,
    )>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut image_pool: ResMut<crate::image_pool::ImageMeshPool>,
    mut materials: ResMut<Assets<DragonBonesMaterial>>,
    mut material_cache: ResMut<DragonBonesMaterials>,
) {
    let (factory, bindings) = runtime.split_mut();
    scratch.begin_frame(factory.armatures.len());
    let SyncScratch {
        child_links,
        resolved,
        slot_sync,
        touched,
    } = &mut *scratch;

    for (entity, instance, global, visibility, child) in &roots {
        let idx = instance.armature;
        if !matches!(factory.armatures.get(idx.index()), Some(Some(_)))
            || !bindings
                .get(&idx)
                .is_some_and(|binding| binding.root == entity)
        {
            continue;
        }
        touched.push(idx.index());
        if let Some(link) = child {
            child_links.push((idx, *link));
        } else {
            let mut affine = global.affine();
            affine.translation.z += sorting.armature_z_step * idx.index() as f32;
            resolved[idx.index()] = Some((affine, *visibility != Visibility::Hidden));
        }
    }

    // ECS iteration need not visit parents first. Retry only links waiting
    // for a parent, and stop on broken or cyclic hierarchies.
    while !child_links.is_empty() {
        let previous = child_links.len();
        child_links.retain(|&(child_idx, link)| {
            let parent = link.parent.index();
            let Some(&Some((affine, visible))) = resolved.get(parent) else {
                return true;
            };
            let Ok((_, owner, slot_ref, ..)) = slots.get(link.parent_slot) else {
                return false;
            };
            if slot_ref.armature != link.parent
                || !bindings.get(&link.parent).is_some_and(|b| {
                    b.root == owner.parent()
                        && b.slots
                            .get(slot_ref.slot.index())
                            .is_some_and(|(entity, _)| *entity == link.parent_slot)
                })
            {
                return false;
            }
            let Some(armature) = &factory.armatures[parent] else {
                return false;
            };
            let Some(slot) = armature.slots.get(slot_ref.slot.index()) else {
                return false;
            };
            let active = slot.child_armature == Some(child_idx);
            resolved[child_idx.index()] = Some((
                slot_world(affine, slot, true),
                visible && active && slot_visible(armature, slot),
            ));
            false
        });
        if child_links.len() == previous {
            break;
        }
    }

    // Child roots must be written even if no slot needs updating.
    for (entity, instance, mut global, mut visibility, child) in &mut roots {
        let idx = instance.armature;
        let Some(binding) = bindings.get_mut(&idx).filter(|b| b.root == entity) else {
            continue;
        };
        let Some(&Some((affine, visible))) = resolved.get(idx.index()) else {
            if child.is_some() {
                visibility.set_if_neq(Visibility::Hidden);
                binding.last_root = None;
                binding.last_pose = None;
            }
            continue;
        };
        // Transform propagation may have overwritten the slot transforms even
        // if a simultaneous sorting change cancels the root's z movement.
        let propagated = global.is_changed();
        if child.is_some() {
            write_global_transform(&mut global, affine);
            visibility.set_if_neq(if visible {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
        slot_sync[idx.index()] = if config.skip_clean_armatures {
            let Some(armature) = &factory.armatures[idx.index()] else {
                continue;
            };
            let pose = armature_pose_hash(armature);
            // Atlas and display commands invalidate last_pose even when the
            // replacement has identical geometry and transform data.
            let mode = if binding.last_pose != Some(pose) {
                SlotSync::Full
            } else if propagated
                || binding.last_root != Some(affine)
                || binding.last_visible != Some(visible)
            {
                SlotSync::TransformOnly
            } else {
                continue;
            };
            binding.last_root = Some(affine);
            binding.last_pose = Some(pose);
            binding.last_visible = Some(visible);
            mode
        } else {
            // The first sync after re-enabling the optimization must run.
            binding.last_root = None;
            binding.last_pose = None;
            binding.last_visible = None;
            SlotSync::Full
        };
    }

    // An external handle replacement or asset removal can happen while the
    // pose is clean. Check these without waking the other slots for writes.
    let assets_changed = meshes.is_changed();
    for (
        entity,
        owner,
        slot_ref,
        mut global,
        mut visibility,
        mut mesh_handle,
        mut material,
        mut visual,
    ) in &mut slots
    {
        let idx = slot_ref.armature.index();
        let Some(&mode) = slot_sync.get(idx) else {
            continue;
        };
        let mode = if mode == SlotSync::Full || owner.is_changed() || slot_ref.is_changed() {
            SlotSync::Full
        } else {
            mode
        };
        if mode == SlotSync::Clean
            && !mesh_handle.is_changed()
            && (!assets_changed || meshes.contains(&mesh_handle.0))
        {
            continue;
        }
        let Some(&Some((root_affine, armature_visible))) = resolved.get(idx) else {
            continue;
        };
        let Some(binding) = bindings
            .get_mut(&slot_ref.armature)
            .filter(|b| b.root == owner.parent())
        else {
            continue;
        };
        let Some(armature) = &factory.armatures[idx] else {
            continue;
        };
        let Some(slot) = armature.slots.get(slot_ref.slot.index()) else {
            continue;
        };
        let Some((bound_entity, owned)) = binding.slots.get(slot_ref.slot.index()) else {
            continue;
        };
        if *bound_entity != entity || slot.idx != slot_ref.slot {
            continue;
        }
        let recover = *owned != mesh_handle.0 || !meshes.contains(owned);
        // Bevy also reports our own sorting notifications as Mesh2d changes.
        if mode == SlotSync::Clean && !recover {
            continue;
        }
        visibility.set_if_neq(if armature_visible && slot_visible(armature, slot) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });

        if mode == SlotSync::Full || recover {
            // Resolve the new atlas before building geometry. Most dirty poses
            // only move a slot and can keep their current image handle.
            let mut atlas_page_changed = false;
            if let Some((image, size)) = slot.texture_atlas_ref().and_then(|atlas| {
                // A single registered set is always the original atlas.
                // Compare the key directly instead of hashing the handle string.
                let pages = if binding.atlas_sets.len() == 1 && atlas.name == binding.atlas_key {
                    binding.atlas_sets.values().next()
                } else {
                    binding.atlas_sets.get(&atlas.name)
                }?;
                pages.get(atlas.index)
            }) && (visual.atlas_image != *image || visual.atlas_size != *size)
            {
                visual.atlas_image = image.clone();
                visual.atlas_size = *size;
                atlas_page_changed = true;
            }
            let blend = DragonBonesBlend::from_core(slot.blend_mode);
            let offset = slot_color_offset(slot);
            if atlas_page_changed || visual.blend != blend || visual.color_offset != offset {
                visual.blend = blend;
                visual.color_offset = offset;
                sync_material(
                    &mut visual,
                    &mut material,
                    binding,
                    &mut materials,
                    &mut material_cache,
                );
            }

            let color = slot_color(slot);
            let visual_hash = slot_visual_hash(slot);
            let rebuild = recover
                || atlas_page_changed
                || visual.last_display_frame != slot.display_frame
                || visual.content_hash != visual_hash;
            let owned = &mut binding.slots[slot_ref.slot.index()].1;
            // Only image quads can be pooled. Rebuilding a shared quad also
            // handles tint-only writes without cloning and then discarding buffers.
            let replace = recover
                || ((rebuild || visual.color != color) && !image_pool.try_make_private(owned.id()));
            if rebuild || replace {
                let (mesh, kind, weighted, unskinned) = build_slot_visual(
                    slot,
                    armature,
                    visual.atlas_size,
                    armature.armature_data().scale,
                );
                if replace {
                    let new = meshes.add(mesh);
                    let old = std::mem::replace(owned, new.clone());
                    *mesh_handle = Mesh2d(new);
                    image_pool.release(old.id(), &mut meshes);
                } else {
                    *meshes.get_mut(&*owned).expect("validated slot mesh") = mesh;
                }
                visual.kind = kind;
                visual.last_display_frame = slot.display_frame;
                visual.content_hash = visual_hash;
                visual.color = color;
                visual.weighted = weighted;
                visual.unskinned = unskinned;
            } else if visual.kind == SlotRenderKind::ArmatureSpace
                && let Some(weighted) = visual.weighted.as_ref()
                && let Some(mut mesh) = meshes.get_mut(&mesh_handle.0)
            {
                update_weighted_positions(weighted, armature, slot_deform(slot), &mut mesh);
            } else if visual.kind == SlotRenderKind::ArmatureSpace
                && let Some(unskinned) = visual.unskinned.as_mut()
                && unskinned.surface.is_some()
                && let Some(mut mesh) = meshes.get_mut(&mesh_handle.0)
            {
                update_surface_positions(unskinned, armature, slot_deform(slot), &mut mesh);
            } else if visual.kind == SlotRenderKind::Local
                && let Some(unskinned) = visual.unskinned.as_mut()
                && !slot_deform(slot).is_empty()
                && let Some(mut mesh) = meshes.get_mut(&mesh_handle.0)
            {
                update_unskinned_positions(unskinned, slot_deform(slot), &mut mesh);
            }

            if visual.color != color
                && let Some(mut mesh) = meshes.get_mut(&mesh_handle.0)
            {
                apply_vertex_color(&mut mesh, color);
                visual.color = color;
            }
        }

        // A display switch can change coordinate space on this very frame.
        // A child display has no mesh but its slot still anchors the child.
        let local = visual.kind == SlotRenderKind::Local || slot.child_armature.is_some();
        let world = slot_world(root_affine, slot, local);
        if visual.last_z != world.translation.z {
            // Bevy 0.20 extracts a changed transform but retains the old
            // Transparent2d sort key until the mesh is queued again.
            visual.last_z = world.translation.z;
            mesh_handle.set_changed();
        }
        write_global_transform(&mut global, world);
    }
}

/// Resolve simultaneous page, blend and offset changes once. A binding owns
/// one reference per shared material until teardown. Nonzero offsets use a
/// dedicated uniform for this slot.
fn sync_material(
    visual: &mut DragonBonesSlotVisual,
    material: &mut MeshMaterial2d<DragonBonesMaterial>,
    binding: &mut ArmatureBinding,
    materials: &mut Assets<DragonBonesMaterial>,
    cache: &mut DragonBonesMaterials,
) {
    let image = &visual.atlas_image;
    if visual.color_offset != Vec4::ZERO {
        if let Some(handle) = &visual.offset_material {
            if let Some(mut asset) = materials.get_mut(handle) {
                if asset.texture != *image {
                    asset.texture = image.clone();
                }
                asset.blend = visual.blend;
                asset.color_offset = visual.color_offset;
            }
        } else {
            let handle = materials.add(DragonBonesMaterial {
                texture: image.clone(),
                blend: visual.blend,
                color_offset: visual.color_offset,
            });
            binding.dynamic_materials.push(handle.clone());
            visual.offset_material = Some(handle.clone());
            *material = MeshMaterial2d(handle);
        }
        return;
    }

    if let Some(handle) = visual.offset_material.take() {
        materials.remove(handle.id());
        binding
            .dynamic_materials
            .retain(|dynamic| dynamic.id() != handle.id());
    }
    let key = MaterialKey::new(image, visual.blend);
    if binding.materials.insert(key) {
        *material = MeshMaterial2d(cache.acquire(image, visual.blend, materials));
    } else if let Some(handle) = cache.handle(key) {
        *material = MeshMaterial2d(handle);
    }
}

/// Positions [`DragonBonesBoneAttachment`] entities after the armature sync.
///
/// Attachment entities are deliberately kept outside the transform hierarchy:
/// if they were children of a bone root, Bevy's propagation would recompute
/// their `GlobalTransform` from a stale local `Transform` (and the adapter's
/// direct `GlobalTransform` writes do not mark descendants as changed).
pub(crate) fn sync_bone_attachments(
    runtime: NonSend<DragonBonesRuntime>,
    roots: Query<(&DragonBonesInstance, &GlobalTransform), Without<DragonBonesBoneAttachment>>,
    mut attachments: Query<(
        &DragonBonesBoneAttachment,
        &mut GlobalTransform,
        &mut DragonBonesAttachmentStatus,
    )>,
) {
    for (attachment, mut global, mut status) in &mut attachments {
        let Ok((instance, root)) = roots.get(attachment.root) else {
            status.set_if_neq(DragonBonesAttachmentStatus::MissingRoot);
            continue;
        };
        if !runtime
            .bindings
            .get(&instance.armature)
            .is_some_and(|b| b.root == attachment.root)
        {
            status.set_if_neq(DragonBonesAttachmentStatus::MissingRoot);
            continue;
        }
        let Some(bone) = runtime.bone_transform(instance.armature, &attachment.bone) else {
            status.set_if_neq(DragonBonesAttachmentStatus::MissingBone);
            continue;
        };
        let world = root.affine() * bone * attachment.offset.compute_affine();
        write_global_transform(&mut global, world);
        status.set_if_neq(DragonBonesAttachmentStatus::Attached);
    }
}
