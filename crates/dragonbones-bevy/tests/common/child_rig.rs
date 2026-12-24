//! Synthetic armature displays shared by the hierarchy tests and sync benchmark.

use std::sync::Arc;

use bevy::prelude::*;
use dragonbones_bevy::{AtlasAsset, DragonBonesArmature, SkeletonAsset};
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::{Value, json};

/// A chain of armatures ending in one textured slot.
pub fn chain(depth: usize) -> Value {
    assert!(depth >= 2);
    let armatures = (0..depth)
        .map(|i| {
            let display = if i + 1 == depth {
                json!({"type":"image", "name":"tex"})
            } else {
                json!({"type":"armature", "name":format!("level{}", i+1), "inheritAnimation":true})
            };
            json!({
                "name":format!("level{i}"), "type":"Armature", "frameRate":24,
                "bone":[{"name":"root"}],
                "slot":[{"name":"slot","parent":"root"}],
                "skin":[{"name":"","slot":[{"name":"slot","display":[display]}]}],
                "animation":[{"name":"idle","duration":1,"playTimes":0,"bone":[{"name":"root"}]}]
            })
        })
        .collect::<Vec<_>>();
    json!({"name":"SyntheticChild","version":"5.5","frameRate":24,"armature":armatures})
}

pub fn install(app: &mut App, skeleton: &Value) -> DragonBonesArmature {
    let mut parser = ObjectDataParser::new();
    let data = parser.parse_dragon_bones_data(skeleton, 1.0).unwrap();
    let mut page = TextureAtlasData::default();
    let atlas = json!({
        "name":"SyntheticChild","imagePath":"synthetic.png","width":32,"height":32,
        "SubTexture":[{"name":"tex","x":0,"y":0,"width":16,"height":16}]
    });
    assert!(parser.parse_texture_atlas_data(&atlas, &mut page, 1.0));
    DragonBonesArmature {
        armature_name: skeleton["armature"][0]["name"].as_str().unwrap().to_owned(),
        animation: Some("idle".into()),
        skeleton: app
            .world_mut()
            .resource_mut::<Assets<SkeletonAsset>>()
            .add(SkeletonAsset {
                data: Arc::new(data),
            }),
        atlas: app
            .world_mut()
            .resource_mut::<Assets<AtlasAsset>>()
            .add(AtlasAsset {
                data: page,
                texture: Handle::default(),
            }),
    }
}
