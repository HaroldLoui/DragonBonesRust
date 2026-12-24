//! Replay every clip in the shipped assets. DB_REPLAY_MODE selects normal,
//! paused or cached playback. Set DB_REPLAY_DUMP to a file to record the first
//! 120 frames instead of timing warmed playback. Compare files with cmp.
mod common;

use dragonbones_core::armature::NullArmatureProxy;
use dragonbones_core::factory::BaseFactory;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

const DT: f64 = 1.0 / 60.0;

// Encode each frame as a length-prefixed sequence of little-endian f64 values.
// Include children and all deform values, retaining signed zeros and NaN bits.
fn record(factory: &BaseFactory, bytes: &mut Vec<u8>, out: &mut impl Write) {
    bytes.clear();
    let mut add = |x: f64| bytes.extend_from_slice(&x.to_le_bytes());
    for arm in factory.armatures.iter().flatten() {
        add(arm.idx.index() as f64);
        add(arm.cache_frame_index as f64);
        add(arm.bones.len() as f64);
        add(arm.slots.len() as f64);
        let bones = arm.bones.iter().map(|bone| &bone.global_transform_matrix);
        let slots = arm.slots.iter().map(|slot| &slot.global_transform_matrix);
        for m in bones.chain(slots) {
            for x in [m.a, m.b, m.c, m.d, m.tx, m.ty] {
                add(x);
            }
        }
        for bone in &arm.bones {
            add(bone.global_alpha);
            add(f64::from(bone.visible));
        }
        for slot in &arm.slots {
            add(slot.global_alpha);
            add(slot.draw_rank as f64);
            add(slot.display_index as f64);
            add(f64::from(slot.visible));
            let c = slot.color_transform;
            for x in [
                c.red_multiplier,
                c.green_multiplier,
                c.blue_multiplier,
                c.alpha_multiplier,
                c.alpha_offset,
                c.red_offset,
                c.green_offset,
                c.blue_offset,
            ] {
                add(x);
            }
            if let Some(frame) = slot.display_frame.and_then(|i| slot.display_frames.get(i)) {
                add(frame.deform_vertices.len() as f64);
                for &x in &frame.deform_vertices {
                    add(x);
                }
            } else {
                add(-1.);
            }
        }
    }
    out.write_all(&(bytes.len() as u64).to_le_bytes()).unwrap();
    out.write_all(bytes).unwrap();
}

fn main() {
    let mode = std::env::var("DB_REPLAY_MODE").unwrap_or_else(|_| "normal".into());
    assert!(matches!(mode.as_str(), "normal" | "paused" | "cached"));
    let mut dump = std::env::var_os("DB_REPLAY_DUMP")
        .map(|path| BufWriter::new(std::fs::File::create(path).unwrap()));
    let frames = if dump.is_some() { 120 } else { 300 };
    let mut bytes = Vec::new();
    let mut total = Duration::ZERO;
    let mut clips = 0;
    for asset in common::load_assets() {
        let key = asset.stem.strip_suffix("_ske").unwrap();
        let atlas = common::asset_root()
            .join(key)
            .join(format!("{key}_tex.json"));
        let mut factory = BaseFactory::new();
        let data = factory
            .parse_dragon_bones_data(&serde_json::from_str(&asset.text).unwrap(), key)
            .unwrap();
        assert!(factory.parse_texture_atlas_data(
            &serde_json::from_slice(&std::fs::read(atlas).unwrap()).unwrap(),
            key
        ));
        let mut elapsed = Duration::ZERO;
        for name in &data.armature_names {
            for clip in &data.armatures[name].animation_names {
                let id = factory
                    .build_armature(name, key, "", key, Box::new(NullArmatureProxy::new()))
                    .unwrap();
                factory.attach_armature(factory.root_clock(), id).unwrap();
                if mode == "cached" {
                    factory.set_armature_cache_frame_rate(id, 24.);
                }
                let state = factory
                    .armature_mut(id)
                    .animation
                    .goto_and_play_by_time(clip, 0., 0)
                    .unwrap();
                if dump.is_none() {
                    for _ in 0..if mode == "cached" { 480 } else { 30 } {
                        factory.advance_time(DT);
                    }
                }
                if mode == "paused" {
                    factory
                        .armature_mut(id)
                        .animation
                        .state_mut(state)
                        .unwrap()
                        .time_scale = 0.;
                }
                let start = Instant::now();
                for _ in 0..frames {
                    factory.advance_time(std::hint::black_box(DT));
                    if let Some(out) = &mut dump {
                        record(&factory, &mut bytes, out);
                    }
                }
                elapsed += start.elapsed();
                clips += 1;
                factory.dispose_armature(id);
                factory.advance_time(0.);
            }
        }
        if dump.is_none() {
            println!("{key} {elapsed:?}");
        }
        total += elapsed;
    }
    if let Some(mut out) = dump {
        out.flush().unwrap();
        println!("{mode} recorded {clips} clips × {frames} frames");
    } else {
        println!("{mode} {clips} clips × {frames} frames in {total:?}");
    }
}
