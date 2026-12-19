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
    ArmatureBinding, DragonBonesBoneAttachment, DragonBonesChildArmature, DragonBonesInstance,
    DragonBonesRuntime, DragonBonesSlot, DragonBonesSyncConfig,
};

/// Frame-local lookups indexed by Core's arena. Keep capacity across frames,
/// but clear only live entries even after a large scene has been unloaded.
#[derive(Default)]
pub(crate) struct SyncScratch {
    child_links: Vec<(ArmatureIdx, DragonBonesChildArmature)>,
    resolved: Vec<Option<(Affine3A, bool)>>,
    dirty: Vec<bool>,
    touched: Vec<usize>,
}

impl SyncScratch {
    fn begin_frame(&mut self, len: usize) {
        self.child_links.clear();
        // Clear before truncating. Arena indices may be reused by new entities.
        for i in self.touched.drain(..) {
            self.resolved[i] = None;
            self.dirty[i] = false;
        }
        self.resolved.resize(len, None);
        self.dirty.resize(len, false);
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
        &ChildOf,
        &DragonBonesSlot,
        &mut GlobalTransform,
        &mut Visibility,
        &mut Mesh2d,
        &mut MeshMaterial2d<DragonBonesMaterial>,
        &mut DragonBonesSlotVisual,
    )>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<DragonBonesMaterial>>,
    mut material_cache: ResMut<DragonBonesMaterials>,
) {
    let (factory, bindings) = runtime.split_mut();
    scratch.begin_frame(factory.armatures.len());
    let SyncScratch {
        child_links,
        resolved,
        dirty,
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
            let Ok((owner, slot_ref, ..)) = slots.get(link.parent_slot) else {
                return false;
            };
            if slot_ref.armature != link.parent
                || !bindings
                    .get(&link.parent)
                    .is_some_and(|b| b.root == owner.parent())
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
    let mut any_dirty = false;
    for (entity, instance, mut global, mut visibility, child) in &mut roots {
        let idx = instance.armature;
        let Some(binding) = bindings.get_mut(&idx).filter(|b| b.root == entity) else {
            continue;
        };
        let Some(&Some((affine, visible))) = resolved.get(idx.index()) else {
            if child.is_some() {
                visibility.set_if_neq(Visibility::Hidden);
                binding.last_root = None;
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
        if config.skip_clean_armatures {
            let Some(armature) = &factory.armatures[idx.index()] else {
                continue;
            };
            let pose = armature_pose_hash(armature);
            if !propagated
                && binding.last_root == Some(affine)
                && binding.last_pose == Some(pose)
                && binding.last_visible == Some(visible)
            {
                continue;
            }
            binding.last_root = Some(affine);
            binding.last_pose = Some(pose);
            binding.last_visible = Some(visible);
        } else {
            // The first sync after re-enabling the optimization must run.
            binding.last_root = None;
            binding.last_pose = None;
            binding.last_visible = None;
        }
        dirty[idx.index()] = true;
        any_dirty = true;
    }
    if !any_dirty {
        return;
    }

    for (owner, slot_ref, mut global, mut visibility, mut mesh_handle, mut material, mut visual) in
        &mut slots
    {
        let idx = slot_ref.armature.index();
        if dirty.get(idx) != Some(&true) {
            continue;
        }
        let Some((root_affine, armature_visible)) = resolved[idx] else {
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
        debug_assert_eq!(slot.idx, slot_ref.slot);
        visibility.set_if_neq(if armature_visible && slot_visible(armature, slot) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });

        // Resolve the new atlas before building geometry. Most dirty poses
        // only move a slot and can keep their current image handle.
        let mut atlas_page_changed = false;
        if let Some((image, size)) = slot
            .texture_atlas_ref()
            .and_then(|atlas| binding.atlas_sets.get(&atlas.name)?.get(atlas.index))
            && (visual.atlas_image != *image || visual.atlas_size != *size)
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

        // Per-slot tint lives in the mesh vertex color attribute, so every slot
        // of an atlas page shares one material.
        let color = slot_color(slot);
        let visual_hash = slot_visual_hash(slot);
        // Rebuild when the display frame changes *or* the frame content changed
        // without an index change (e.g. `replace_texture_data` / `replace_skin`).
        if atlas_page_changed
            || visual.last_display_frame != slot.display_frame
            || visual.content_hash != visual_hash
        {
            // `build_slot_visual` already bakes `color` into vertex colors.
            let (mesh, kind, weighted, unskinned) = build_slot_visual(
                slot,
                armature,
                visual.atlas_size,
                armature.armature_data().scale,
            );
            if let Some(mut target) = meshes.get_mut(&mesh_handle.0) {
                *target = mesh;
            }
            visual.kind = kind;
            visual.last_display_frame = slot.display_frame;
            visual.content_hash = visual_hash;
            visual.color = color;
            visual.weighted = weighted;
            visual.unskinned = unskinned;
        } else if visual.kind == SlotRenderKind::ArmatureSpace
            && let Some(weighted) = visual.weighted.as_mut()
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

        if visual.color != color
            && let Some(mut mesh) = meshes.get_mut(&mesh_handle.0)
        {
            apply_vertex_color(&mut mesh, color);
            visual.color = color;
        }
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
    instances: Query<&DragonBonesInstance>,
    roots: Query<&GlobalTransform, Without<DragonBonesBoneAttachment>>,
    mut attachments: Query<(&DragonBonesBoneAttachment, &mut GlobalTransform)>,
) {
    for (attachment, mut global) in &mut attachments {
        let Ok(instance) = instances.get(attachment.root) else {
            continue;
        };
        let Some(armature) = runtime.armature(instance.armature) else {
            continue;
        };
        let Some(bone_idx) = armature.get_bone(&attachment.bone) else {
            continue;
        };
        let Some(bone) = armature.bones.get(bone_idx.index()) else {
            continue;
        };
        let Ok(root) = roots.get(attachment.root) else {
            continue;
        };
        let bone_world = matrix_to_affine3a(&bone.base.global_transform_matrix, 0.0);
        let world = root.affine() * bone_world * attachment.offset.compute_affine();
        write_global_transform(&mut global, world);
    }
}
