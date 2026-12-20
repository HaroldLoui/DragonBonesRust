//! Integration tests for the Bevy adapter's ECS-facing behaviour: asset
//! loading through [`DragonBonesPlugin`], slot spawning, transform sync, and the
//! despawn → dispose lifecycle that reclaims core arenas and GPU assets.
//!
//! The tests run a real (headless) [`App`] with `MinimalPlugins` + `AssetPlugin`,
//! so all schedule wiring and asset bookkeeping is exercised, but nothing is
//! rendered.

use std::sync::Arc;

use bevy::app::PostUpdate;
use bevy::asset::{AssetApp, AssetPlugin};
use bevy::prelude::*;
use dragonbones_bevy::{
    AtlasAsset, DragonBonesArmature, DragonBonesInstance, DragonBonesMaterial, DragonBonesPlugin,
    DragonBonesRuntime, DragonBonesSlot, DragonBonesSlotVisual, DragonBonesSyncConfig,
    SkeletonAsset, SlotRenderKind,
};
use dragonbones_core::armature::ArmatureIdx;
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::Value;
use std::path::PathBuf;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn test_app_with_sync_config(config: DragonBonesSyncConfig) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin {
            file_path: assets_dir().to_string_lossy().into_owned(),
            ..default()
        })
        // `DragonBonesPlugin` registers the custom material (and its asset) for
        // us; only the mesh asset type needs an explicit `init_asset`.
        .init_asset::<Mesh>();
    // Inserted before the plugin: `DragonBonesPlugin` uses `init_resource`, which
    // keeps an existing value.
    app.insert_resource(config);
    app.add_plugins(DragonBonesPlugin);
    app
}

fn test_app() -> App {
    test_app_with_sync_config(DragonBonesSyncConfig::default())
}

/// Parses the Dragon rig with the core parser and stores it as adapter assets.
fn install_dragon_assets(app: &mut App) -> (Handle<SkeletonAsset>, Handle<AtlasAsset>) {
    let dir = assets_dir();
    let skeleton_json: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("Dragon/Dragon_ske.json")).expect("read Dragon_ske.json"),
    )
    .expect("parse Dragon_ske.json");
    let atlas_json: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("Dragon/Dragon_tex.json")).expect("read Dragon_tex.json"),
    )
    .expect("parse Dragon_tex.json");

    let mut parser = ObjectDataParser::default();
    let data = parser
        .parse_dragon_bones_data(&skeleton_json, 1.0)
        .expect("core parses Dragon skeleton");
    let mut atlas_data = TextureAtlasData::default();
    assert!(parser.parse_texture_atlas_data(&atlas_json, &mut atlas_data, 1.0));

    let skeleton = app
        .world_mut()
        .resource_mut::<Assets<SkeletonAsset>>()
        .add(SkeletonAsset {
            data: Arc::new(data),
        });
    let atlas = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas_data,
            // Rendering is not exercised here, so the atlas page image does not
            // need to exist as an asset.
            texture: Handle::default(),
        });
    (skeleton, atlas)
}

fn spawn_armature(
    app: &mut App,
    skeleton: &Handle<SkeletonAsset>,
    atlas: &Handle<AtlasAsset>,
) -> Entity {
    app.world_mut()
        .spawn((
            DragonBonesArmature {
                skeleton: skeleton.clone(),
                atlas: atlas.clone(),
                armature_name: "Dragon".to_owned(),
                animation: Some("stand".to_owned()),
            },
            // DragonBones data is y-down; the adapter expects the caller to flip
            // once at the armature root.
            Transform::from_scale(Vec3::new(0.75, -0.75, 1.0)),
        ))
        .id()
}

fn instance(app: &App, root: Entity) -> (ArmatureIdx, Vec<Entity>) {
    let instance = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("adapter builds a DragonBonesInstance");
    (instance.armature, instance.slots.clone())
}

fn armature_is_live(app: &App, armature: ArmatureIdx) -> bool {
    app.world()
        .get_non_send::<DragonBonesRuntime>()
        .expect("runtime resource")
        .factory
        .armatures[armature.index()]
    .is_some()
}

#[test]
fn building_an_armature_shares_one_material_and_syncs_slots() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_armature(&mut app, &skeleton, &atlas);

    app.update();

    let (armature, slots) = instance(&app, root);
    assert!(armature_is_live(&app, armature));
    assert!(slots.len() > 10, "Dragon rig spawns many slots");
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1,
        "all slots of one atlas page share a single DragonBonesMaterial"
    );
    assert!(
        app.world().resource::<Assets<Mesh>>().len() >= slots.len(),
        "every slot owns a mesh asset"
    );

    // The sync system ran in PostUpdate: per-slot z follows the core draw order.
    for (order, slot) in slots.iter().enumerate() {
        let global = app.world().get::<GlobalTransform>(*slot).expect("slot GT");
        let expected_z = order as f32 * 0.001;
        assert!(
            (global.translation().z - expected_z).abs() < 1e-6,
            "slot {order} z is {} but the adapter should write {expected_z}",
            global.translation().z
        );
    }

    // Per-slot tint travels through vertex colors, not through the material.
    let mesh_handle = app
        .world()
        .get::<Mesh2d>(slots[0])
        .expect("slot mesh")
        .0
        .clone();
    let mesh = app
        .world()
        .resource::<Assets<Mesh>>()
        .get(&mesh_handle)
        .expect("mesh asset");
    assert!(
        mesh.attribute(Mesh::ATTRIBUTE_COLOR).is_some(),
        "slot meshes must carry a vertex color attribute for per-slot tinting"
    );
}

#[test]
fn despawning_the_root_releases_core_and_gpu_state() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_armature(&mut app, &skeleton, &atlas);

    app.update();
    let (armature, slots) = instance(&app, root);
    let mesh_count = app.world().resource::<Assets<Mesh>>().len();
    assert!(mesh_count >= slots.len());

    app.world_mut().entity_mut(root).despawn();
    app.update();

    assert!(app.world().get_entity(root).is_err());
    assert!(
        !armature_is_live(&app, armature),
        "core dispose must be flushed by the advance step of the same frame"
    );
    assert_eq!(
        app.world().resource::<Assets<Mesh>>().len(),
        0,
        "all slot meshes are removed with the armature"
    );
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        0,
        "the shared atlas material is removed with the last armature"
    );
    let runtime = app
        .world()
        .get_non_send::<DragonBonesRuntime>()
        .expect("runtime resource");
    assert!(
        runtime.factory.data_map.is_empty(),
        "skeleton data registration is released with the last armature"
    );
    assert!(
        runtime.factory.atlas_map.is_empty(),
        "atlas registration is released with the last armature"
    );
}

#[test]
fn two_armatures_share_material_and_data_until_the_last_one_is_dropped() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let first = spawn_armature(&mut app, &skeleton, &atlas);
    let second = spawn_armature(&mut app, &skeleton, &atlas);

    app.update();

    let (first_armature, _) = instance(&app, first);
    let (second_armature, _) = instance(&app, second);
    assert_ne!(first_armature, second_armature);
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1,
        "both armatures of the same atlas share one material"
    );

    app.world_mut().entity_mut(first).despawn();
    app.update();

    assert!(!armature_is_live(&app, first_armature));
    assert!(armature_is_live(&app, second_armature));
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1,
        "the second armature keeps the shared material alive"
    );
    assert!(
        !app.world()
            .get_non_send::<DragonBonesRuntime>()
            .expect("runtime resource")
            .factory
            .data_map
            .is_empty(),
        "shared skeleton registration survives while one armature is alive"
    );

    app.world_mut().entity_mut(second).despawn();
    app.update();

    assert!(!armature_is_live(&app, second_armature));
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        0
    );
    let runtime = app
        .world()
        .get_non_send::<DragonBonesRuntime>()
        .expect("runtime resource");
    assert!(runtime.factory.data_map.is_empty());
    assert!(runtime.factory.atlas_map.is_empty());
}

/// Tampering with a slot's `GlobalTransform` is the observable probe for the
/// armature-level dirty check: a clean armature must not rewrite it, a dirty one
/// must.
const TAMPERED_X: f32 = 12_345.0;

fn tampered_slot(app: &mut App, slots: &[Entity]) -> Entity {
    let slot = slots[1];
    *app.world_mut()
        .get_mut::<GlobalTransform>(slot)
        .expect("slot GlobalTransform") =
        GlobalTransform::from_translation(Vec3::new(TAMPERED_X, 0.0, 0.0));
    slot
}

fn slot_x(app: &App, slot: Entity) -> f32 {
    app.world()
        .get::<GlobalTransform>(slot)
        .expect("slot GlobalTransform")
        .translation()
        .x
}

#[test]
fn idle_armature_skips_slot_writes_until_the_pose_changes() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_armature(&mut app, &skeleton, &atlas);
    app.update();
    let (_, slots) = instance(&app, root);

    // No animation advance between these two syncs, so the pose is unchanged.
    let slot = tampered_slot(&mut app, &slots);
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(
        slot_x(&app, slot),
        TAMPERED_X,
        "a clean armature must not rewrite slot transforms"
    );

    // Advancing the animation changes the pose, so the armature becomes dirty and
    // the adapter writes the slot transforms again.
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .expect("runtime resource");
        runtime.factory.advance_time(1.0 / 60.0);
    }
    app.world_mut().run_schedule(PostUpdate);
    assert_ne!(
        slot_x(&app, slot),
        TAMPERED_X,
        "an animated armature must be re-synced"
    );
}

#[test]
fn skip_clean_armatures_can_be_disabled() {
    let mut app = test_app_with_sync_config(DragonBonesSyncConfig {
        skip_clean_armatures: false,
    });
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_armature(&mut app, &skeleton, &atlas);
    app.update();
    let (_, slots) = instance(&app, root);

    let slot = tampered_slot(&mut app, &slots);
    app.world_mut().run_schedule(PostUpdate);
    assert_ne!(
        slot_x(&app, slot),
        TAMPERED_X,
        "with the dirty check disabled every slot is written every sync"
    );
}

#[test]
fn hiding_the_root_hides_its_slots_and_restoring_shows_them_again() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_armature(&mut app, &skeleton, &atlas);
    app.update();

    let (_armature, slots) = instance(&app, root);
    for slot in &slots {
        assert!(
            matches!(
                *app.world()
                    .get::<Visibility>(*slot)
                    .expect("slot visibility"),
                Visibility::Inherited
            ),
            "visible slots inherit visibility so ancestors can hide them"
        );
    }

    app.world_mut().entity_mut(root).insert(Visibility::Hidden);
    app.update();
    for slot in &slots {
        assert!(
            matches!(
                *app.world()
                    .get::<Visibility>(*slot)
                    .expect("slot visibility"),
                Visibility::Hidden
            ),
            "hiding the armature root hides every slot"
        );
    }

    app.world_mut()
        .entity_mut(root)
        .insert(Visibility::Inherited);
    app.update();
    for slot in &slots {
        assert!(
            matches!(
                *app.world()
                    .get::<Visibility>(*slot)
                    .expect("slot visibility"),
                Visibility::Inherited
            ),
            "showing the root again restores inherited visibility"
        );
    }
}

/// Reads the UV attribute of a slot's mesh.
fn mesh_uvs(app: &App, slot: Entity) -> Vec<[f32; 2]> {
    let handle = app
        .world()
        .get::<Mesh2d>(slot)
        .expect("slot mesh")
        .0
        .clone();
    let mesh = app
        .world()
        .resource::<Assets<Mesh>>()
        .get(&handle)
        .expect("mesh asset");
    match mesh
        .attribute(Mesh::ATTRIBUTE_UV_0)
        .expect("slot mesh has UVs")
    {
        bevy::mesh::VertexAttributeValues::Float32x2(values) => values.clone(),
        _ => panic!("expected float32x2 UVs"),
    }
}

#[test]
fn replacing_slot_texture_data_rebuilds_the_mesh_in_the_same_frame() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_armature(&mut app, &skeleton, &atlas);
    app.update();

    let (armature, slots) = instance(&app, root);
    // Pick a slot whose current display frame has an explicit texture region.
    let (slot_entity, slot_idx, frame_index) = slots
        .iter()
        .find_map(|entity| {
            // Image slots derive their UVs from the atlas region, so a region
            // change must show up in the mesh; mesh slots bake geometry UVs.
            if app.world().get::<DragonBonesSlotVisual>(*entity)?.kind != SlotRenderKind::Local {
                return None;
            }
            let slot_idx = app.world().get::<DragonBonesSlot>(*entity)?.slot;
            let mut runtime = app
                .world_mut()
                .get_non_send_mut::<DragonBonesRuntime>()
                .expect("runtime");
            let core_armature = runtime.factory.armatures[armature.index()]
                .as_mut()
                .expect("live armature");
            let slot = core_armature
                .slots
                .iter()
                .find(|slot| slot.idx == slot_idx)?;
            let frame_index = slot.display_frame?;
            slot.display_frames[frame_index]
                .texture_data
                .as_ref()
                .filter(|texture| texture.region.width > 0.0)?;
            Some((*entity, slot_idx, frame_index))
        })
        .expect("Dragon has a textured slot");

    let uvs_before = mesh_uvs(&app, slot_entity);

    // Simulate a runtime `replace_texture_data`: change the region without
    // touching the slot's display index (as core's replace APIs do).
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .expect("runtime");
        let core_armature = runtime.factory.armatures[armature.index()]
            .as_mut()
            .expect("live armature");
        let slot = core_armature
            .slots
            .iter_mut()
            .find(|slot| slot.idx == slot_idx)
            .expect("slot");
        let mut texture = slot.display_frames[frame_index]
            .texture_data
            .as_deref()
            .cloned()
            .expect("texture data");
        texture.region.x += 3.0;
        texture.region.width = (texture.region.width - 2.0).max(1.0);
        // Official replace path: write through `replace_texture_data`, which
        // marks the display data dirty; core then re-resolves `slot.texture_data`.
        slot.replace_texture_data(Some(texture), -1);
    }

    app.update();

    let uvs_after = mesh_uvs(&app, slot_entity);
    assert_ne!(
        uvs_before, uvs_after,
        "the adapter must notice display-frame content changes that keep the display index"
    );
}

#[test]
fn shared_image_meshes_detach_for_tint_and_display_writes_and_release_on_last_owner() {
    use bevy::mesh::VertexAttributeValues;
    let mut app = test_app();
    share_images(&mut app, true);
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let a = spawn_armature(&mut app, &skeleton, &atlas);
    let b = spawn_armature(&mut app, &skeleton, &atlas);
    app.update();
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    let (id, first) = instance(&app, a);
    let (id_b, second) = instance(&app, b);
    let green = |app: &App, entity| {
        let mesh = app
            .world()
            .resource::<Assets<Mesh>>()
            .get(mesh_id(app, entity))
            .unwrap();
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("image quad must have colors")
        };
        colors[0][1]
    };
    assert_eq!(first.len(), second.len());
    for (&left, &right) in first.iter().zip(&second) {
        assert_eq!(mesh_id(&app, left), mesh_id(&app, right));
    }
    let original = mesh_id(&app, second[0]);
    let before = mesh_uvs(&app, second[1]);
    let tint_id = app.world().get::<DragonBonesSlot>(first[0]).unwrap().slot;
    let uv_id = app.world().get::<DragonBonesSlot>(first[1]).unwrap().slot;
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap();
        let arm = runtime.factory.armature_mut(id);
        arm.animation.reset();
        arm.slots[tint_id.index()].color_transform.green_multiplier = 0.25;
        let slot = &mut arm.slots[uv_id.index()];
        let frame = slot.display_frame.unwrap();
        let mut texture = slot.display_frames[frame]
            .texture_data
            .as_deref()
            .unwrap()
            .clone();
        texture.region.x += 4.0;
        slot.color_transform.green_multiplier = 0.75;
        slot.replace_texture_data(Some(texture), -1);
        runtime.factory.advance_one(id, 0.0);
    }
    app.world_mut().run_schedule(PostUpdate);
    let tinted = mesh_id(&app, first[0]);
    assert_ne!(tinted, original);
    assert_eq!(green(&app, first[0]), 0.25);
    assert_eq!(green(&app, second[0]), 1.0);
    assert_eq!(green(&app, first[1]), 0.75);
    assert_eq!(green(&app, second[1]), 1.0);
    assert_ne!(mesh_uvs(&app, first[1]), before);
    assert_eq!(mesh_uvs(&app, second[1]), before);
    assert_eq!(mesh_id(&app, first[2]), mesh_id(&app, second[2]));
    app.world_mut().entity_mut(a).despawn();
    app.update();
    assert!(app.world().resource::<Assets<Mesh>>().get(tinted).is_none());
    assert!(
        app.world()
            .resource::<Assets<Mesh>>()
            .get(original)
            .is_some()
    );
    // Last writer must also leave the lookup table before changing the mesh.
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .factory
        .armature_mut(id_b)
        .slots[tint_id.index()]
    .color_transform
    .green_multiplier = 0.5;
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(mesh_id(&app, second[0]), original);
    let c = spawn_armature(&mut app, &skeleton, &atlas);
    app.update();
    let (_, third) = instance(&app, c);
    assert_eq!(green(&app, second[0]), 0.5);
    assert_eq!(green(&app, third[0]), 1.0);
    assert_ne!(mesh_id(&app, second[0]), mesh_id(&app, third[0]));
    for root in [b, c] {
        app.world_mut().entity_mut(root).despawn();
        app.update();
    }
    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
}

fn share_images(app: &mut App, enabled: bool) {
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = enabled;
}

fn mesh_id(app: &App, slot: Entity) -> AssetId<Mesh> {
    app.world().get::<Mesh2d>(slot).unwrap().0.id()
}

#[test]
fn sharing_only_affects_new_builds_and_repairs_a_clean_slot_without_touching_foreign_assets() {
    for skip_clean_armatures in [false, true] {
        let mut app = test_app_with_sync_config(DragonBonesSyncConfig {
            skip_clean_armatures,
        });
        let (skeleton, atlas) = install_dragon_assets(&mut app);
        let private = spawn_armature(&mut app, &skeleton, &atlas);
        app.update();
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        share_images(&mut app, true);
        let a = spawn_armature(&mut app, &skeleton, &atlas);
        let b = spawn_armature(&mut app, &skeleton, &atlas);
        app.update();
        share_images(&mut app, false);
        let later = spawn_armature(&mut app, &skeleton, &atlas);
        app.update();
        let (_, left) = instance(&app, a);
        let (_, right) = instance(&app, b);
        let shared = mesh_id(&app, left[0]);
        assert_eq!(shared, mesh_id(&app, right[0]));
        let first = mesh_id(&app, instance(&app, private).1[0]);
        let last = mesh_id(&app, instance(&app, later).1[0]);
        assert_ne!(first, last);
        assert_ne!(first, shared);
        assert_ne!(last, shared);
        let uv = mesh_uvs(&app, left[0]);
        let foreign = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Rectangle::default()));
        app.world_mut().get_mut::<Mesh2d>(left[0]).unwrap().0 = foreign.clone();
        app.world_mut().run_schedule(PostUpdate);
        let repaired = mesh_id(&app, left[0]);
        assert_ne!(repaired, foreign.id());
        assert_ne!(repaired, shared);
        assert_eq!(mesh_uvs(&app, left[0]), uv);
        assert_eq!(mesh_id(&app, right[0]), shared);
        // Remove an asset while two slots still refer to it. A new build may
        // encounter the dead pool entry before either owner has synced.
        let missing = mesh_id(&app, left[1]);
        let uv = mesh_uvs(&app, right[1]);
        app.world_mut()
            .resource_mut::<Assets<Mesh>>()
            .remove(missing)
            .unwrap();
        share_images(&mut app, true);
        let c = spawn_armature(&mut app, &skeleton, &atlas);
        app.update();
        let fresh = mesh_id(&app, instance(&app, c).1[1]);
        assert_ne!(fresh, missing);
        assert_ne!(mesh_id(&app, left[1]), mesh_id(&app, right[1]));
        for slot in [left[1], right[1]] {
            assert_ne!(mesh_id(&app, slot), fresh);
            assert_eq!(mesh_uvs(&app, slot), uv);
        }
        let d = spawn_armature(&mut app, &skeleton, &atlas);
        app.update();
        assert_eq!(mesh_id(&app, instance(&app, d).1[1]), fresh);
        for root in [a, b, c, d, private, later] {
            app.world_mut().entity_mut(root).despawn();
        }
        app.update();
        let assets = app.world().resource::<Assets<Mesh>>();
        assert_eq!(assets.len(), 1);
        assert!(
            assets
                .get(&foreign)
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_COLOR)
                .is_none()
        );
    }
}
