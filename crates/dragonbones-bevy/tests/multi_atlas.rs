//! Multi-atlas adapter path: one skeleton whose slots use two `_tex.json` pages.

use std::sync::Arc;

use bevy::asset::{AssetApp, AssetPlugin};
use bevy::image::Image;
use bevy::prelude::*;
use bevy::sprite_render::MeshMaterial2d;
use dragonbones_bevy::{
    AtlasAsset, DragonBonesArmature, DragonBonesCommand, DragonBonesExtraAtlases,
    DragonBonesInstance, DragonBonesMaterial, DragonBonesPlugin, DragonBonesRuntime,
    DragonBonesSlot, DragonBonesSlotVisual, SkeletonAsset,
};
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::json;

fn skeleton() -> serde_json::Value {
    json!({
        "frameRate": 24,
        "name": "MultiAtlas",
        "version": "5.5",
        "compatibleVersion": "5.5",
        "armature": [{
            "type": "Armature",
            "frameRate": 24,
            "name": "A",
            "aabb": { "x": 0, "y": 0, "width": 32, "height": 32 },
            "bone": [{ "name": "root" }],
            "slot": [
                { "name": "s0", "parent": "root" },
                { "name": "s1", "parent": "root" }
            ],
            "skin": [{
                "name": "",
                "slot": [
                    { "name": "s0", "display": [{ "type": "image", "name": "t0", "path": "t0" }] },
                    { "name": "s1", "display": [{ "type": "image", "name": "t1", "path": "t1" }] }
                ]
            }]
        }]
    })
}

fn atlas(name: &str, texture: &str) -> TextureAtlasData {
    let raw = json!({
        "name": name,
        "imagePath": format!("{name}.png"),
        "width": 32,
        "height": 32,
        "SubTexture": [{ "name": texture, "x": 0, "y": 0, "width": 16, "height": 16 }]
    });
    let mut data = TextureAtlasData::default();
    assert!(
        ObjectDataParser::default().parse_texture_atlas_data(&raw, &mut data, 1.0),
        "atlas parses"
    );
    data
}

#[test]
fn slots_follow_their_own_atlas_page() {
    for share in [false, true] {
        check_slot_pages(share);
    }
}

fn check_slot_pages(share: bool) {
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

    let data = ObjectDataParser::default()
        .parse_dragon_bones_data(&skeleton(), 1.0)
        .expect("skeleton parses");
    let skeleton = app
        .world_mut()
        .resource_mut::<Assets<SkeletonAsset>>()
        .add(SkeletonAsset {
            data: Arc::new(data),
        });
    let image0 = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let image1 = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let primary = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("page0", "t0"),
            texture: image0.clone(),
        });
    let secondary = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("page1", "t1"),
            texture: image1.clone(),
        });

    let root = app
        .world_mut()
        .spawn((
            DragonBonesArmature {
                skeleton,
                atlas: primary,
                armature_name: "A".to_owned(),
                animation: None,
            },
            DragonBonesExtraAtlases(vec![secondary]),
            Transform::default(),
        ))
        .id();
    app.update();

    let instance = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("instance");
    assert_eq!(instance.slots.len(), 2);
    // Identical vertex data on different images still needs distinct pool entries.
    assert_ne!(
        app.world().get::<Mesh2d>(instance.slots[0]).unwrap().0,
        app.world().get::<Mesh2d>(instance.slots[1]).unwrap().0
    );
    let mut query = app
        .world_mut()
        .query::<(&DragonBonesSlot, &DragonBonesSlotVisual)>();
    let visuals: Vec<(usize, Handle<Image>)> = query
        .iter(app.world())
        .map(|(slot, visual)| (slot.slot.index(), visual.atlas_image.clone()))
        .collect();
    assert_eq!(visuals.len(), 2);
    let page_of = |slot: usize| {
        visuals
            .iter()
            .find(|(idx, _)| *idx == slot)
            .map(|(_, image)| image.clone())
            .expect("slot visual")
    };
    assert_eq!(page_of(0), image0);
    assert_eq!(page_of(1), image1);
    assert_eq!(
        app.world()
            .resource::<Assets<dragonbones_bevy::DragonBonesMaterial>>()
            .len(),
        2,
        "two atlas pages with the same blend need two shared materials"
    );
}

#[test]
fn replace_atlas_command_refreshes_the_page_and_slot_image() {
    for share in [false, true] {
        check_atlas_replacement(share);
    }
}

fn check_atlas_replacement(share: bool) {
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

    let data = ObjectDataParser::default()
        .parse_dragon_bones_data(&skeleton(), 1.0)
        .expect("skeleton parses");
    let skeleton = app
        .world_mut()
        .resource_mut::<Assets<SkeletonAsset>>()
        .add(SkeletonAsset {
            data: Arc::new(data),
        });
    let image0 = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let image1 = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let image2 = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let primary = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("page0", "t0"),
            texture: image0,
        });
    let secondary = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("page1", "t1"),
            texture: image1,
        });
    let root = app
        .world_mut()
        .spawn((
            DragonBonesArmature {
                skeleton,
                atlas: primary,
                armature_name: "A".to_owned(),
                animation: None,
            },
            DragonBonesExtraAtlases(vec![secondary]),
            Transform::default(),
        ))
        .id();
    let request = app
        .world()
        .get::<DragonBonesArmature>(root)
        .unwrap()
        .clone();
    let extras = app
        .world()
        .get::<DragonBonesExtraAtlases>(root)
        .unwrap()
        .clone();
    let peer = app
        .world_mut()
        .spawn((request.clone(), extras.clone()))
        .id();
    app.update();

    let mut replacement = atlas("page1", "t1");
    std::sync::Arc::make_mut(replacement.textures.get_mut("t1").expect("texture"))
        .region
        .x = 8.0;
    let same_layout = replacement.clone();
    let replacement = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: replacement,
            texture: image2.clone(),
        });
    let armature = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("instance")
        .armature;
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(root, 1, replacement));
    app.update();

    let region_x = {
        let runtime = app
            .world()
            .get_non_send::<DragonBonesRuntime>()
            .expect("runtime");
        runtime.factory.armature(armature).slots[1]
            .texture_data
            .as_ref()
            .map(|texture| texture.region.x)
    };
    assert_eq!(
        region_x,
        Some(8.0),
        "slot texture data must follow the replaced page"
    );

    let mut query = app
        .world_mut()
        .query::<(&DragonBonesSlot, &DragonBonesSlotVisual)>();
    let image = query
        .iter(app.world())
        .find(|(slot, _)| slot.slot.index() == 1)
        .map(|(_, visual)| visual.atlas_image.clone())
        .expect("slot visual");
    assert_eq!(image, image2, "slot visual must use the new page image");

    // A new bitmap with identical region metadata does not change any core
    // transform or content revision. The adapter must still notice it.
    let next = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::default());
    let page = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: same_layout,
            texture: next.clone(),
        });
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(root, 1, page));
    app.update();
    let slot = app.world().get::<DragonBonesInstance>(root).unwrap().slots[1];
    let visual = app.world().get::<DragonBonesSlotVisual>(slot).unwrap();
    assert_eq!(visual.atlas_image, next);
    let material = app
        .world()
        .get::<MeshMaterial2d<DragonBonesMaterial>>(slot)
        .unwrap();
    let assets = app.world().resource::<Assets<DragonBonesMaterial>>();
    assert_eq!(assets.get(&material.0).unwrap().texture, next);
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(
        app.world()
            .get::<DragonBonesSlotVisual>(slot)
            .unwrap()
            .atlas_image,
        next
    );
    let late = app.world_mut().spawn((request, extras)).id();
    app.update();
    for actor in [root, peer, late] {
        let slot = app.world().get::<DragonBonesInstance>(actor).unwrap().slots[1];
        let visual = app.world().get::<DragonBonesSlotVisual>(slot).unwrap();
        assert_eq!(
            visual.atlas_image, next,
            "same live registration for {actor}"
        );
        let textures = app
            .world()
            .get::<dragonbones_bevy::DragonBonesTextureStatus>(actor)
            .unwrap();
        assert_eq!(textures.pages()[1].image, next.id());
        assert!(textures.is_ready());
    }
    let invalid = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas("wrong", "other"),
            texture: Handle::default(),
        });
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(root, 3, invalid));
    app.update();
    let errors = app
        .world()
        .resource::<Messages<dragonbones_bevy::DragonBonesCommandError>>();
    assert_eq!(
        errors.iter_current_update_messages().last().unwrap().kind,
        dragonbones_bevy::DragonBonesCommandErrorKind::AtlasPageNotFound
    );
    assert_eq!(
        app.world()
            .get::<DragonBonesSlotVisual>(slot)
            .unwrap()
            .atlas_image,
        next
    );
    for entity in [root, peer, late] {
        app.world_mut().entity_mut(entity).despawn();
    }
    app.update();
    assert!(
        app.world()
            .resource::<Assets<DragonBonesMaterial>>()
            .is_empty()
    );
}

#[test]
fn page_replacement_validates_and_refreshes_even_the_inactive_frames() {
    use dragonbones_bevy::prelude::*;
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .init_asset::<Image>()
        .add_plugins(DragonBonesPlugin);
    let mut data = skeleton();
    data["armature"][0]["skin"][0]["slot"][0]["display"] = json!([
        {"type":"image","name":"t0"},{"type":"image","name":"t1"}
    ]);
    data["armature"][0]["skin"][0]["slot"]
        .as_array_mut()
        .unwrap()
        .pop();
    data["armature"][0]["slot"].as_array_mut().unwrap().pop();
    let parsed = ObjectDataParser::default()
        .parse_dragon_bones_data(&data, 1.)
        .unwrap();
    let skeleton = app
        .world_mut()
        .resource_mut::<Assets<SkeletonAsset>>()
        .add(SkeletonAsset {
            data: Arc::new(parsed),
        });
    let make_page = |app: &mut App, x: Option<f64>| {
        let mut page = atlas("both", "t0");
        if let Some(x) = x {
            let mut second = page.get_texture("t0").unwrap().clone();
            second.name = "t1".into();
            second.region.x = x;
            page.add_texture(second);
        }
        let texture = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(Image::default());
        app.world_mut()
            .resource_mut::<Assets<AtlasAsset>>()
            .add(AtlasAsset {
                data: page,
                texture,
            })
    };
    let initial = make_page(&mut app, Some(8.0));
    let missing = make_page(&mut app, None);
    let valid = make_page(&mut app, Some(16.0));
    let root = app
        .world_mut()
        .spawn(DragonBonesArmature {
            skeleton,
            atlas: initial,
            armature_name: "A".into(),
            animation: None,
        })
        .id();
    app.update();
    let id = app
        .world()
        .get::<DragonBonesInstance>(root)
        .unwrap()
        .armature;
    let region = |app: &App| {
        app.world()
            .get_non_send::<DragonBonesRuntime>()
            .unwrap()
            .armature(id)
            .unwrap()
            .slots[0]
            .display_frames[1]
            .texture_data
            .as_ref()
            .unwrap()
            .region
            .x
    };
    assert_eq!(region(&app), 8.);
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(root, 0, missing));
    app.update();
    assert_eq!(region(&app), 8.);
    assert_eq!(
        app.world()
            .resource::<Messages<DragonBonesCommandError>>()
            .iter_current_update_messages()
            .last()
            .unwrap()
            .kind,
        DragonBonesCommandErrorKind::TextureNotFound
    );
    app.world_mut()
        .write_message(DragonBonesCommand::replace_atlas(root, 0, valid));
    app.update();
    assert_eq!(region(&app), 16.);
}
