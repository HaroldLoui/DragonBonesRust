//! Color offset (DragonBones `ColorTransform` offsets) travels in the mesh
//! vertex attribute `ATTRIBUTE_COLOR_OFFSET` so slots keep sharing one material.

use std::path::PathBuf;
use std::sync::Arc;

use bevy::asset::{AssetApp, AssetPlugin};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::sprite_render::MeshMaterial2d;
use dragonbones_bevy::{
    ATTRIBUTE_COLOR_OFFSET, AtlasAsset, DragonBonesArmature, DragonBonesInstance,
    DragonBonesMaterial, DragonBonesPlugin, DragonBonesRuntime, DragonBonesSlot, SkeletonAsset,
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

fn spawn_dragon(app: &mut App) -> (Entity, dragonbones_core::armature::ArmatureIdx, Entity) {
    let dir = assets_dir();
    let skeleton_json: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("Dragon/Dragon_ske.json")).unwrap())
            .unwrap();
    let atlas_json: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("Dragon/Dragon_tex.json")).unwrap())
            .unwrap();
    let mut parser = ObjectDataParser::default();
    let data = parser
        .parse_dragon_bones_data(&skeleton_json, 1.0)
        .expect("parse Dragon");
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
    let root = app
        .world_mut()
        .spawn((
            DragonBonesArmature {
                skeleton,
                atlas,
                armature_name: "Dragon".to_owned(),
                animation: Some("stand".to_owned()),
            },
            Transform::default(),
        ))
        .id();
    app.update();
    let instance = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("instance");
    let slot_entity = instance.slots[0];
    (root, instance.armature, slot_entity)
}

fn mesh_offset(app: &App, slot: Entity) -> Vec4 {
    let handle = &app.world().get::<Mesh2d>(slot).expect("slot mesh").0;
    let mesh = app
        .world()
        .resource::<Assets<Mesh>>()
        .get(handle)
        .expect("mesh asset");
    let Some(VertexAttributeValues::Float32x4(offsets)) = mesh.attribute(ATTRIBUTE_COLOR_OFFSET)
    else {
        panic!("missing ATTRIBUTE_COLOR_OFFSET on slot mesh");
    };
    assert!(!offsets.is_empty());
    let first = offsets[0];
    assert!(offsets.iter().all(|value| *value == first));
    Vec4::from_array(first)
}

fn slot_material_id(app: &App, slot: Entity) -> AssetId<DragonBonesMaterial> {
    app.world()
        .get::<MeshMaterial2d<DragonBonesMaterial>>(slot)
        .expect("slot material")
        .0
        .id()
}

#[test]
fn color_offset_uses_vertex_attribute_without_splitting_shared_material() {
    for share in [false, true] {
        check_color_offset(share);
    }
}

fn check_color_offset(share: bool) {
    let mut app = test_app();
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    let (root, armature, slot_entity) = spawn_dragon(&mut app);
    let request = app
        .world()
        .get::<DragonBonesArmature>(root)
        .unwrap()
        .clone();
    let peer = app.world_mut().spawn(request).id();
    app.update();
    let peer_slot = app.world().get::<DragonBonesInstance>(peer).unwrap().slots[0];
    let original_mesh = app.world().get::<Mesh2d>(slot_entity).unwrap().0.id();
    let shared_material = slot_material_id(&app, slot_entity);
    assert_eq!(
        original_mesh == app.world().get::<Mesh2d>(peer_slot).unwrap().0.id(),
        share
    );
    assert_eq!(slot_material_id(&app, peer_slot), shared_material);
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1
    );
    let _ = app.world().get::<DragonBonesSlot>(slot_entity).unwrap();
    assert_eq!(mesh_offset(&app, slot_entity), Vec4::ZERO);

    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .expect("runtime");
        let slot = runtime
            .factory
            .armature_mut(armature)
            .slots
            .first_mut()
            .unwrap();
        slot.color_transform.red_offset = 0.5;
        slot.color_transform.alpha_offset = 0.25;
    }
    app.update();
    assert_eq!(mesh_offset(&app, peer_slot), Vec4::ZERO);
    assert_eq!(
        slot_material_id(&app, slot_entity),
        shared_material,
        "non-zero color offset must keep the shared material"
    );
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1
    );
    if !share {
        assert_eq!(
            app.world().get::<Mesh2d>(slot_entity).unwrap().0.id(),
            original_mesh
        );
    } else {
        assert_ne!(
            app.world().get::<Mesh2d>(slot_entity).unwrap().0.id(),
            app.world().get::<Mesh2d>(peer_slot).unwrap().0.id(),
            "writing a color offset must copy-on-write a pooled mesh"
        );
    }
    let offset = mesh_offset(&app, slot_entity);
    assert!(
        (offset.x - 0.5).abs() < 1e-6 && (offset.w - 0.25).abs() < 1e-6,
        "vertex color offset: {offset:?}"
    );

    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .expect("runtime");
        let slot = runtime
            .factory
            .armature_mut(armature)
            .slots
            .first_mut()
            .unwrap();
        slot.color_transform.red_offset = 0.0;
        slot.color_transform.alpha_offset = 0.0;
    }
    app.update();
    assert_eq!(mesh_offset(&app, slot_entity), Vec4::ZERO);
    assert_eq!(slot_material_id(&app, slot_entity), shared_material);
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1
    );
}
