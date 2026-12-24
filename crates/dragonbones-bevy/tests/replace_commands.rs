//! Integration tests for runtime content replacement (`ReplaceSkin` /
//! `ReplaceDisplay`) through the Bevy command message.

use std::path::PathBuf;
use std::sync::Arc;

use bevy::asset::{AssetApp, AssetPlugin};
use bevy::prelude::*;
use dragonbones_bevy::{
    AtlasAsset, DragonBonesArmature, DragonBonesCommand, DragonBonesCommandError,
    DragonBonesInstance, DragonBonesPlugin, DragonBonesRuntime, SkeletonAsset,
};
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::Value;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin {
            file_path: assets_dir().to_string_lossy().into_owned(),
            ..default()
        })
        .init_asset::<Mesh>()
        .add_plugins(DragonBonesPlugin);
    app
}

/// Installs the Wallnut skeleton/atlas directly (headless; no image asset).
fn install_wallnut_assets(app: &mut App) -> (Handle<SkeletonAsset>, Handle<AtlasAsset>) {
    let dir = assets_dir().join("Wallnut");
    let skeleton_json: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("Wallnut_ske.json")).expect("read skeleton"),
    )
    .expect("parse skeleton JSON");
    let atlas_json: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("Wallnut_tex.json")).expect("read atlas"),
    )
    .expect("parse atlas JSON");

    let mut parser = ObjectDataParser::default();
    let data = parser
        .parse_dragon_bones_data(&skeleton_json, 1.0)
        .expect("parse Wallnut skeleton");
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
            texture: Handle::default(),
        });
    (skeleton, atlas)
}

fn spawn_wallnut(app: &mut App) -> Entity {
    let (skeleton, atlas) = install_wallnut_assets(app);
    app.world_mut()
        .spawn((
            DragonBonesArmature {
                skeleton,
                atlas,
                armature_name: "Wall-nut".to_owned(),
                animation: None,
            },
            Transform::from_scale(Vec3::new(1.0, -1.0, 1.0)),
        ))
        .id()
}

fn armature_index(app: &App, root: Entity) -> dragonbones_core::armature::ArmatureIdx {
    app.world()
        .get::<DragonBonesInstance>(root)
        .expect("adapter instance")
        .armature
}

/// `(armature slot index, spawned slot entity)` for `body_front`.
fn body_front_slot(app: &App, root: Entity) -> (usize, Entity) {
    let armature = armature_index(app, root);
    let runtime = app
        .world()
        .get_non_send::<DragonBonesRuntime>()
        .expect("runtime resource");
    let position = runtime.factory.armatures[armature.index()]
        .as_ref()
        .expect("armature alive")
        .slots
        .iter()
        .position(|slot| slot.slot_name == "body_front")
        .expect("body_front slot");
    let entity = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("instance")
        .slots[position];
    (position, entity)
}

fn slot_texture_name(app: &App, root: Entity) -> Option<String> {
    let armature = armature_index(app, root);
    let runtime = app
        .world()
        .get_non_send::<DragonBonesRuntime>()
        .expect("runtime resource");
    runtime.factory.armatures[armature.index()]
        .as_ref()
        .expect("armature alive")
        .slots
        .iter()
        .find(|slot| slot.slot_name == "body_front")
        .and_then(|slot| slot.texture_data.as_ref())
        .map(|texture| texture.name.clone())
}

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
    match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(bevy::mesh::VertexAttributeValues::Float32x2(values)) => values.clone(),
        Some(_) => panic!("expected float32x2 UVs"),
        None => Vec::new(),
    }
}

fn command_errors(app: &App) -> Vec<DragonBonesCommandError> {
    app.world()
        .resource::<Messages<DragonBonesCommandError>>()
        .iter_current_update_messages()
        .cloned()
        .collect()
}

fn wallnut_pair(share: bool) -> (App, Entity, Entity, Entity) {
    let mut app = test_app();
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    let root = spawn_wallnut(&mut app);
    let request = app
        .world()
        .get::<DragonBonesArmature>(root)
        .unwrap()
        .clone();
    let peer = app.world_mut().spawn(request).id();
    app.update();
    let (_, peer_slot) = body_front_slot(&app, peer);
    let (_, slot_entity) = body_front_slot(&app, root);
    assert_eq!(
        app.world().get::<Mesh2d>(peer_slot).unwrap().0
            == app.world().get::<Mesh2d>(slot_entity).unwrap().0,
        share
    );
    (app, root, slot_entity, peer_slot)
}

#[test]
fn replace_display_command_updates_texture_and_mesh_in_the_same_frame() {
    for share in [false, true] {
        check_replace_display(share);
    }
}

fn check_replace_display(share: bool) {
    let (mut app, root, slot_entity, peer_slot) = wallnut_pair(share);
    assert_eq!(slot_texture_name(&app, root).as_deref(), Some("front0"));
    let before = mesh_uvs(&app, slot_entity);

    app.world_mut()
        .write_message(DragonBonesCommand::replace_display(
            root,
            "body_front",
            "body_front3",
        ));
    app.update();

    assert_eq!(
        slot_texture_name(&app, root).as_deref(),
        Some("front3"),
        "the command must resolve the replacement display's texture"
    );
    assert_ne!(
        mesh_uvs(&app, slot_entity),
        before,
        "the slot mesh must be rebuilt with the new UVs in the same frame"
    );
    let after = mesh_uvs(&app, slot_entity);
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(mesh_uvs(&app, slot_entity), after);
    assert_eq!(mesh_uvs(&app, peer_slot), before);
    assert!(command_errors(&app).is_empty());
}

#[test]
fn clear_display_command_empties_the_slot() {
    for share in [false, true] {
        check_clear_display(share);
    }
}

fn check_clear_display(share: bool) {
    let (mut app, root, slot_entity, peer_slot) = wallnut_pair(share);
    let before = mesh_uvs(&app, peer_slot);
    app.world_mut()
        .write_message(DragonBonesCommand::clear_display(root, "body_front"));
    app.update();

    assert_eq!(slot_texture_name(&app, root), None);
    assert_eq!(mesh_uvs(&app, peer_slot), before);
    assert_ne!(
        app.world().get::<Mesh2d>(peer_slot).unwrap().0,
        app.world().get::<Mesh2d>(slot_entity).unwrap().0
    );
    // The mesh is rebuilt to the empty placeholder (three zeroed vertices).
    assert!(
        mesh_uvs(&app, slot_entity)
            .iter()
            .all(|uv| uv == &[0.0, 0.0])
    );
    assert!(command_errors(&app).is_empty());
}

#[test]
fn unknown_skin_is_reported_without_changing_the_armature() {
    let mut app = test_app();
    let root = spawn_wallnut(&mut app);
    app.update();

    app.world_mut()
        .write_message(DragonBonesCommand::replace_skin(root, "does-not-exist"));
    app.update();

    let errors = command_errors(&app);
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].message.contains("does-not-exist"),
        "error should name the missing skin: {errors:?}"
    );
    assert_eq!(slot_texture_name(&app, root).as_deref(), Some("front0"));
}

#[test]
fn cached_paused_displays_and_atlas_swaps_refresh_without_a_time_step() {
    use dragonbones_bevy::DragonBonesAnimationStatus;
    let (mut app, root, slot, peer_slot) = wallnut_pair(true);
    let mut roots = app
        .world_mut()
        .query_filtered::<Entity, With<DragonBonesArmature>>();
    let peer = roots.iter(app.world()).find(|&e| e != root).unwrap();
    for entity in [root, peer] {
        app.world_mut()
            .write_message(DragonBonesCommand::pause(entity));
        app.world_mut()
            .write_message(DragonBonesCommand::set_cache_frame_rate(entity, 24.));
    }
    app.update();
    let frame = |app: &App, entity| {
        app.world()
            .get::<DragonBonesAnimationStatus>(entity)
            .unwrap()
            .cache_frame_index()
            .expect("paused actor uses the cache")
    };
    let index = frame(&app, root);
    let original = mesh_uvs(&app, slot);
    let handle = app
        .world()
        .get::<DragonBonesArmature>(root)
        .unwrap()
        .atlas
        .clone();
    let mut atlases = app.world_mut().resource_mut::<Assets<AtlasAsset>>();
    let mut page = atlases.get(&handle).unwrap().clone();
    Arc::make_mut(page.data.textures.get_mut("front0").unwrap())
        .region
        .x += 1.;
    let replacement = atlases.add(page);
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(root, 0, replacement));
    app.update();
    assert!(command_errors(&app).is_empty());
    let changed = mesh_uvs(&app, slot);
    assert_ne!(original, changed, "the atlas region changed");
    assert_eq!(mesh_uvs(&app, peer_slot), changed);
    app.world_mut()
        .write_message(DragonBonesCommand::replace_display(
            root,
            "body_front",
            "body_front3",
        ));
    app.update();
    assert_eq!(slot_texture_name(&app, root).as_deref(), Some("front3"));
    assert_ne!(mesh_uvs(&app, slot), changed);
    app.world_mut()
        .write_message(DragonBonesCommand::clear_display(root, "body_front"));
    app.update();
    assert!(slot_texture_name(&app, root).is_none());
    assert_eq!(
        app.world().get::<Visibility>(slot),
        Some(&Visibility::Hidden)
    );
    assert_eq!(mesh_uvs(&app, peer_slot), changed);
    assert_eq!(frame(&app, root), index);
}
