//! Compare the full A → B → A replay against the first pass, including the
//! uncached control. Slot creation order stays stable across draw-order changes.
mod common;

use dragonbones_core::armature::{ArmatureIdx, NullArmatureProxy};
use dragonbones_core::factory::BaseFactory;
use std::path::Path;

const STEPS: usize = 72;
const EPSILON: f64 = 1e-7;

fn pose(f: &BaseFactory, id: ArmatureIdx) -> Vec<Option<[f64; 6]>> {
    let armature = f.armature(id);
    let components = |m: &dragonbones_core::geom::Matrix| [m.a, m.b, m.c, m.d, m.tx, m.ty];
    let bones = armature
        .bones
        .iter()
        .map(|bone| Some(components(&bone.global_transform_matrix)));
    // Slot.ts:698-700 leaves an empty slot's previous matrix untouched.
    // Compare the presence of its display, and its matrix when displayed.
    let slots = armature.slots.iter().map(|slot| {
        slot.display
            .map(|_| components(&slot.global_transform_matrix))
    });
    bones.chain(slots).collect()
}

fn check(folder: &str, armature: &str, a: &str, b: &str, rate: f64, reset: bool) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets")
        .join(folder);
    let read = |kind: &str| common::read_value(&dir.join(format!("{folder}_{kind}.json")));
    let mut f = BaseFactory::new();
    let key = format!("{folder}_ske");
    f.parse_dragon_bones_data(&read("ske"), &key).unwrap();
    assert!(f.parse_texture_atlas_data(&read("tex"), &key));
    let id = f
        .build_armature(armature, &key, "", &key, Box::new(NullArmatureProxy::new()))
        .unwrap();
    f.attach_armature(f.root_clock(), id).unwrap();
    if rate > 0.0 {
        f.set_armature_cache_frame_rate(id, rate);
    }

    let mut reference = Vec::with_capacity(STEPS);
    for (pass, name) in [a, b, a].into_iter().enumerate() {
        let animation = &mut f.armature_mut(id).animation;
        if reset {
            animation.reset();
        }
        animation.goto_and_play_by_time(name, 0.0, 0).unwrap();
        for step in 0..STEPS {
            f.advance_time(1.0 / 24.0);
            match pass {
                0 => reference.push(pose(&f, id)),
                2 => {
                    let actual = pose(&f, id);
                    let expected = &reference[step];
                    assert!(!expected.is_empty());
                    assert_eq!(expected.len(), actual.len());
                    for (node, (left, right)) in expected.iter().zip(actual).enumerate() {
                        assert!(
                            match (left, right) {
                                (Some(a), Some(b)) =>
                                    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= EPSILON),
                                (None, None) => true,
                                _ => false,
                            },
                            "{folder} {a} → {b} → {a}, rate={rate}, reset={reset}, step={step}, node={node}: {left:?} vs {right:?}"
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

macro_rules! rig {
    ($test:ident, $folder:literal, $arm:literal, $a:literal, $b:literal) => {
        mod $test {
            #[test]
            fn uncached() {
                super::check($folder, $arm, $a, $b, 0.0, false);
                super::check($folder, $arm, $a, $b, 0.0, true);
            }
            #[test]
            fn cached() {
                super::check($folder, $arm, $a, $b, 24.0, false);
            }
            #[test]
            fn cached_with_reset() {
                super::check($folder, $arm, $a, $b, 24.0, true);
            }
        }
    };
}
rig!(dragon, "Dragon", "Dragon", "walk", "stand");
rig!(plant, "PlantAnimate", "MegaGatlingPea", "Shoot", "Idle");
rig!(
    rooster,
    "Rooster_Ani",
    "armatureName",
    "rooster_eat_anim",
    "rooster_idle_anim"
);
