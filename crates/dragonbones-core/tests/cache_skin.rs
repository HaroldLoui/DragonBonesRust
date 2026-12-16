//! Verify default-skin eligibility using a second skin with identical display data.
mod common;

use dragonbones_core::armature::{ArmatureIdx, NullArmatureProxy};
use dragonbones_core::factory::BaseFactory;
use serde_json::Value;
use std::path::Path;

fn setup(skin: &str) -> (BaseFactory, ArmatureIdx) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/Dragon");
    let mut ske = common::read_value(&root.join("Dragon_ske.json"));
    let tex = common::read_value(&root.join("Dragon_tex.json"));
    let skins = ske["armature"][0]["skin"].as_array_mut().unwrap();
    let mut other = skins[0].clone();
    other["name"] = Value::from("alternate");
    skins.push(other);
    let mut f = BaseFactory::new();
    f.parse_dragon_bones_data(&ske, "Dragon").unwrap();
    assert!(f.parse_texture_atlas_data(&tex, "Dragon"));
    let id = f
        .build_armature(
            "Dragon",
            "Dragon",
            skin,
            "Dragon",
            Box::new(NullArmatureProxy::new()),
        )
        .unwrap();
    f.attach_armature(f.root_clock(), id).unwrap();
    f.set_armature_cache_frame_rate(id, 24.0);
    f.armature_mut(id)
        .animation
        .goto_and_play_by_time("walk", 0.0, 0)
        .unwrap();
    f.advance_time(1.0 / 24.0);
    (f, id)
}

#[test]
fn only_default_skin_displays_bind_slot_cache_rows() {
    for (skin, expected) in [("", true), ("alternate", false)] {
        let (f, id) = setup(skin);
        let slot = f
            .armature(id)
            .get_slots()
            .find(|slot| slot.slot_name == "tailTip")
            .unwrap();
        let raw = slot.display_frames[0].raw_display_data.as_ref().unwrap();
        assert_eq!(raw.parent == "alternate", !expected);
        assert_eq!(slot.cached_frame_indices.is_some(), expected, "skin={skin}");
    }
}

#[test]
fn changing_skin_while_playing_rebinds_the_cached_slot() {
    let (mut f, id) = setup("");
    let data = f.armature(id).armature_data();
    let default = data
        .get_skin(data.default_skin.as_deref().unwrap())
        .unwrap()
        .clone();
    let mut other = default.clone();
    other.name = "alternative".into();
    let raw = other.displays["tailTip"][0].as_mut().unwrap();
    std::sync::Arc::make_mut(raw).transform.x += 25.0;
    let slot = f.armature(id).get_slot("tailTip").unwrap();
    let x = f.armature(id).slots[slot.index()]
        .global_transform_matrix
        .tx;
    for (skin, bound) in [(&other, false), (&default, true)] {
        assert!(f.replace_skin(id, "Dragon", skin, true, &[]));
        // A zero delta skips all clock members. Tick inside the same cache frame.
        let previous = f.armature(id).cache_frame_index;
        f.advance_time(1.0 / 240.0);
        assert_eq!(f.armature(id).cache_frame_index, previous);
        let arm = f.armature(id);
        let target = &arm.slots[slot.index()];
        assert_eq!(target.cached_frame_indices.is_some(), bound);
        assert_eq!((target.global_transform_matrix.tx - x).abs() < 1e-7, bound);
    }
}

#[test]
fn restoring_default_skin_can_fill_a_slot_on_an_existing_bone_cache_hit() {
    let (mut f, id) = setup("alternate");
    let data = f.armature(id).armature_data();
    let default = data
        .get_skin(data.default_skin.as_deref().unwrap())
        .unwrap()
        .clone();
    let frame = usize::try_from(f.armature(id).cache_frame_index).unwrap();
    let cache = &f.armature(id).frame_cache.animations["walk"];
    assert!(cache.cached_frames[frame]);
    assert_eq!(cache.slot_indices["tailTip"][frame], -1);

    assert!(f.replace_skin(id, "Dragon", &default, true, &[]));
    f.advance_time(1.0 / 240.0);
    let arm = f.armature(id);
    assert_eq!(usize::try_from(arm.cache_frame_index).unwrap(), frame);
    let row = &arm.frame_cache.animations["walk"].slot_indices["tailTip"];
    assert!(row[frame] >= 0);
    let slot = &arm.slots[arm.get_slot("tailTip").unwrap().index()];
    assert_eq!(slot.cached_frame_indices.as_ref(), Some(row));
}
