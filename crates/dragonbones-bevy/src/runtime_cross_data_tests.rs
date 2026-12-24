//! Cross-data skin replacement: a skin from another skeleton/atlas is applied to
//! the target armature.

use std::sync::Arc;

use crate::{
    AtlasAsset, DragonBonesArmature, DragonBonesCommand, DragonBonesInstance, DragonBonesPlugin,
    DragonBonesRuntime, DragonBonesSlotVisual, SkeletonAsset,
};
use bevy::asset::{AssetApp, AssetPlugin};
use bevy::image::Image;
use bevy::prelude::*;
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::{Value, json};

fn skeleton(name: &str) -> Value {
    let mut data = json!({
        "frameRate": 24,
        "name": name,
        "version": "5.5",
        "compatibleVersion": "5.5",
        "armature": [{
            "type": "Armature",
            "frameRate": 24,
            "name": "A",
            "aabb": { "x": 0, "y": 0, "width": 16, "height": 16 },
            "bone": [{ "name": "root" }],
            "slot": [{ "name": "s", "parent": "root" }],
            "skin": [
                {
                    "name": "",
                    "slot": [{ "name": "s", "display": [{ "type": "image", "name": "base", "path": "base" }] }]
                },
                {
                    "name": "alt",
                    "slot": [{ "name": "s", "display": [{ "type": "image", "name": "alt_tex", "path": "alt_tex" }] }]
                }
            ]
        }]
    });
    let arm = &mut data["armature"][0];
    arm["name"] = json!(name);
    for slot in ["fallback", "target_only"] {
        arm["slot"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":slot, "parent":"root"}));
        if name == "Target" || slot == "fallback" {
            arm["skin"][0]["slot"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":slot,"display":[{"type":"image","name":name}]}));
        }
    }
    arm["skin"].as_array_mut().unwrap().push(json!({"name":"unsupported","slot":[{"name":"s","display":[{"type":"armature","name":"child"}]}]}));
    data
}

fn atlas(name: &str, texture: &str) -> TextureAtlasData {
    let raw = json!({
        "name": name,
        "imagePath": format!("{name}.png"),
        "width": 32,
        "height": 32,
        "SubTexture": [
            { "name": texture, "x": 0, "y": 0, "width": 16, "height": 16 },
            { "name": if texture == "base" { "Target" } else { "Source" },
                "x": 16, "y": 0, "width": 16, "height": 16 }
        ]
    });
    let mut data = TextureAtlasData::default();
    assert!(ObjectDataParser::default().parse_texture_atlas_data(&raw, &mut data, 1.0));
    if texture != "base" {
        let mut base = data.get_texture(texture).unwrap().clone();
        base.name = "base".into();
        data.add_texture(base);
    }
    data
}

fn parse_skeleton(value: &Value) -> dragonbones_core::model::DragonBonesData {
    ObjectDataParser::default()
        .parse_dragon_bones_data(value, 1.0)
        .expect("skeleton parses")
}

#[test]
fn replace_skin_from_another_skeleton_uses_its_texture() {
    for share in [false, true] {
        check_cross_data_skin(share);
    }
}

fn check_cross_data_skin(share: bool) {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .init_asset::<Mesh>()
        .init_asset::<Image>()
        .add_plugins(DragonBonesPlugin);

    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    let target_image = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let source_image = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let target_skeleton =
        app.world_mut()
            .resource_mut::<Assets<SkeletonAsset>>()
            .add(SkeletonAsset {
                data: Arc::new(parse_skeleton(&skeleton("Target"))),
            });
    let target_atlas = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("target_atlas", "base"),
            texture: target_image.clone(),
        });
    let source_skeleton =
        app.world_mut()
            .resource_mut::<Assets<SkeletonAsset>>()
            .add(SkeletonAsset {
                data: Arc::new(parse_skeleton(&skeleton("Source"))),
            });
    let source_atlas = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("source_atlas", "alt_tex"),
            texture: source_image.clone(),
        });

    let root = app
        .world_mut()
        .spawn((
            DragonBonesArmature {
                skeleton: target_skeleton,
                atlas: target_atlas,
                armature_name: "Target".to_owned(),
                animation: None,
            },
            Transform::default(),
        ))
        .id();
    app.update();

    let armature = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("instance")
        .armature;
    for (skin, expected) in [
        ("unsupported", 0),
        ("alt", 1),
        ("alt", 1),
        ("unsupported", 1),
    ] {
        app.world_mut()
            .write_message(DragonBonesCommand::replace_skin_from(
                root,
                "Source",
                skin,
                source_skeleton.clone(),
                vec![source_atlas.clone(), source_atlas.clone()],
            ));
        app.update();
        let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
        assert_eq!(
            runtime.bindings[&armature].extra_registrations.len(),
            expected
        );
        assert_eq!(runtime.data_refs.values().sum::<usize>(), 1 + expected);
        assert_eq!(
            runtime.atlas_refs.values().map(|r| r.users).sum::<usize>(),
            1 + expected
        );
        assert_eq!(runtime.factory.data_map.len(), 1 + expected);
        assert_eq!(runtime.factory.atlas_map.len(), 1 + expected);
    }
    let (texture, atlas_name) = {
        let runtime = app
            .world()
            .get_non_send::<DragonBonesRuntime>()
            .expect("runtime");
        let slots = &runtime.factory.armature(armature).slots;
        let fallback = slots
            .iter()
            .find(|slot| slot.slot_name == "fallback")
            .unwrap();
        assert_eq!(
            fallback.display_frames[0]
                .raw_display_data
                .as_ref()
                .unwrap()
                .name,
            "Source"
        );
        assert!(
            slots
                .iter()
                .find(|slot| slot.slot_name == "target_only")
                .unwrap()
                .display_frames
                .is_empty()
        );
        let slot = slots.iter().find(|slot| slot.slot_name == "s").unwrap();
        (
            slot.texture_data
                .as_ref()
                .map(|texture| texture.name.clone()),
            slot.texture_atlas_ref().map(|atlas| atlas.name.clone()),
        )
    };
    assert_eq!(texture.as_deref(), Some("alt_tex"));
    assert!(
        atlas_name
            .as_deref()
            .is_some_and(|name| name.contains("Source")),
        "texture must come from the source atlas registration: {atlas_name:?}"
    );

    let instance = app.world().get::<DragonBonesInstance>(root).unwrap();
    let slot = instance.slots[0];
    let target_only = instance.slots[2];
    assert_eq!(
        app.world().get::<Visibility>(target_only),
        Some(&Visibility::Hidden),
        "clearing a slot must also remove its visible display"
    );
    assert_eq!(
        app.world()
            .get::<DragonBonesSlotVisual>(slot)
            .unwrap()
            .atlas_image,
        source_image
    );

    // A regular build of the source and the imported skin share the
    // same registration, even if the import listed a page twice.
    let source = app
        .world_mut()
        .spawn(DragonBonesArmature::new(
            source_skeleton,
            source_atlas,
            "Source",
        ))
        .id();
    app.update();
    let replacement = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let page = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("new_source", "alt_tex"),
            texture: replacement.clone(),
        });
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(source, 0, page));
    app.update();
    let images = app
        .world()
        .get::<crate::DragonBonesTextureStatus>(root)
        .unwrap();
    assert_eq!(images.pages().len(), 2);
    assert_eq!(images.pages()[1].image, replacement.id());
    assert!(images.is_ready());
    app.world_mut().entity_mut(source).despawn();
    app.update();
    for (restore, expected) in [(false, replacement), (true, target_image)] {
        if restore {
            app.world_mut()
                .write_message(DragonBonesCommand::replace_skin(root, "default"));
            app.update();
            assert_eq!(
                app.world().get::<Visibility>(target_only),
                Some(&Visibility::Inherited)
            );
        }
        for _ in 0..2 {
            let visual = app.world().get::<DragonBonesSlotVisual>(slot).unwrap();
            assert_eq!(visual.atlas_image, expected);
            let material = app
                .world()
                .get::<bevy::sprite_render::MeshMaterial2d<crate::DragonBonesMaterial>>(slot)
                .unwrap();
            assert_eq!(
                app.world()
                    .resource::<Assets<crate::DragonBonesMaterial>>()
                    .get(&material.0)
                    .unwrap()
                    .texture,
                expected
            );
            app.world_mut().run_schedule(PostUpdate);
        }
    }
    app.world_mut().entity_mut(root).despawn();
    app.update();
    let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
    assert!(runtime.data_refs.is_empty() && runtime.atlas_refs.is_empty());
    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
}
