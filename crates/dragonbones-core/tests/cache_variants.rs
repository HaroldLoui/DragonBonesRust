//! The per-clip cache represents a complete pose. Unlike DragonBonesJS
//! 64b6c69, a partial pose must neither consume nor publish those matrices.
mod common;

use common::{EventLog, RecordingProxy};
use dragonbones_core::animation::{AnimationState, StateId};
use dragonbones_core::armature::{Armature, ArmatureIdx};
use dragonbones_core::core::enums::AnimationFadeOutMode;
use dragonbones_core::event::EventObject;
use dragonbones_core::factory::BaseFactory;
use dragonbones_core::model::AnimationConfig;
use serde_json::json;

const DT: f64 = 1.0 / 24.0;

struct Actor {
    factory: BaseFactory,
    id: ArmatureIdx,
    events: EventLog,
}

impl Actor {
    fn new(cache: bool) -> Self {
        let data = json!({
            "name":"PoseFixture","version":"5.5","frameRate":24,
            "armature":[{
                "name":"actor","type":"Armature","frameRate":24,
                "bone":[{"name":"root"},{"name":"hand","parent":"root"}],
                "slot":[{"name":"body","parent":"root"},{"name":"glove","parent":"hand"}],
                "skin":[{"name":"","slot":[
                    {"name":"body","display":[{"name":"a"},{"name":"b","transform":{"x":7}}]},
                    {"name":"glove","display":[{"name":"c","transform":{"x":3}}]}
                ]}],
                "animation":[
                    {"name":"pose","duration":24,"playTimes":0,"bone":[
                        {"name":"root","translateFrame":[{"x":20,"duration":24}]},
                        {"name":"hand","translateFrame":[{"x":40,"duration":24}]}
                    ]},
                    {"name":"neutral","duration":24,"playTimes":0,"bone":[
                        {"name":"root","translateFrame":[{"x":0,"duration":24}]},
                        {"name":"hand","translateFrame":[{"x":0,"duration":24}]}
                    ]},
                    {"name":"root_only","duration":24,"playTimes":0,"bone":[
                        {"name":"root","translateFrame":[{"x":10,"duration":24}]}
                    ]},
                    {"name":"curve","duration":24,"playTimes":0,
                     "frame":[{"duration":6},{"duration":12,"events":[{"name":"a"}]},
                              {"duration":6,"events":[{"name":"b"}]}],
                     "timeline":[{"type":60,"name":"root","frame":[
                        {"duration":12,"value":1.0,"tweenEasing":0},{"duration":12,"value":0.25,"tweenEasing":0}
                     ]}],
                     "zOrder":{"frame":[{"duration":12},{"duration":12,"zOrder":[0,1]}]},
                     "bone":[{"name":"root",
                        "translateFrame":[{"duration":12,"tweenEasing":0},
                                          {"duration":12,"tweenEasing":0,"x":10,"y":20}],
                        "rotateFrame":[{"duration":12,"tweenEasing":0},
                                       {"duration":12,"tweenEasing":0,"rotate":60,"skew":15}],
                        "scaleFrame":[{"duration":12,"tweenEasing":0},
                                      {"duration":12,"tweenEasing":0,"x":2,"y":0.5}]
                     },{"name":"hand","translateFrame":[{"x":4,"duration":24}]}],
                     "slot":[{"name":"body","displayFrame":[{"duration":24,"value":1}]}]}
                ]
            }]
        });
        let mut factory = BaseFactory::new();
        factory.parse_dragon_bones_data(&data, "fixture").unwrap();
        let events = EventLog::default();
        let mut proxy = RecordingProxy::new(events.clone());
        proxy.record_all();
        let id = factory
            .build_armature("actor", "fixture", "", "", Box::new(proxy))
            .unwrap();
        factory.attach_armature(factory.root_clock(), id).unwrap();
        if cache {
            factory.set_armature_cache_frame_rate(id, 24.0);
        }
        Self {
            factory,
            id,
            events,
        }
    }

    fn arm(&self) -> &Armature {
        self.factory.armature(self.id)
    }

    fn arm_mut(&mut self) -> &mut Armature {
        self.factory.armature_mut(self.id)
    }

    fn play(&mut self, mut config: AnimationConfig) -> StateId {
        let animation = &mut self.arm_mut().animation;
        animation.reset();
        animation.play_config(&mut config).unwrap()
    }

    fn state(&mut self, id: StateId) -> &mut AnimationState {
        self.arm_mut().animation.state_mut(id).unwrap()
    }

    fn step(&mut self, dt: f64) -> [f64; 2] {
        self.factory.advance_time(dt);
        let arm = self.arm();
        ["root", "hand"].map(|name| {
            arm.bones[arm.get_bone(name).unwrap().index()]
                .global_transform_matrix
                .tx
        })
    }
}

fn clip(name: &str) -> AnimationConfig {
    AnimationConfig {
        animation: name.into(),
        play_times: 0,
        fade_in_time: 0.0,
        ..Default::default()
    }
}

fn half() -> AnimationConfig {
    AnimationConfig {
        weight: 0.5,
        ..clip("pose")
    }
}

fn hand() -> AnimationConfig {
    AnimationConfig {
        bone_mask: vec!["hand".into()],
        ..clip("pose")
    }
}

fn replay(first: AnimationConfig, last: AnimationConfig, expected: [f64; 2]) {
    for cache in [false, true] {
        let mut actor = Actor::new(cache);
        actor.play(first.clone());
        actor.step(DT);
        actor.play(clip("neutral"));
        assert_eq!(actor.step(DT), [0.0, 0.0]);
        actor.play(last.clone());
        assert_eq!(actor.step(DT), expected, "cache={cache}");
    }
}

#[test]
fn mask_after_full() {
    replay(clip("pose"), hand(), [0.0, 40.0]);
}

#[test]
fn full_after_mask() {
    replay(hand(), clip("pose"), [20.0, 60.0]);
}

#[test]
fn changing_weight() {
    replay(clip("pose"), half(), [10.0, 30.0]);
}

#[test]
fn full_after_low_weight() {
    replay(half(), clip("pose"), [20.0, 60.0]);
}

#[test]
fn full_after_full() {
    replay(clip("pose"), clip("pose"), [20.0, 60.0]);
}

#[test]
fn one_state_revisits_cached_times_with_new_weights() {
    let mut actor = Actor::new(true);
    let id = actor.play(clip("pose"));
    for weight in [1.0, 0.5, 1.0, 0.75, 1.0] {
        actor.state(id).set_weight(weight);
        for step in 0..48 {
            assert_eq!(
                actor.step(DT),
                [20.0 * weight, 60.0 * weight],
                "weight={weight} step={step}"
            );
            assert_eq!(actor.arm().cache_frame_index >= 0, weight == 1.0);
        }
    }
}

#[test]
fn special_states_never_publish_a_frame() {
    let mut actor = Actor::new(true);
    for config in [
        half(),
        hand(),
        AnimationConfig {
            weight: 0.0,
            ..clip("pose")
        },
        AnimationConfig {
            weight: 1.0 - f64::EPSILON,
            ..clip("pose")
        },
        AnimationConfig {
            bone_mask: vec!["root".into(), "hand".into()],
            ..clip("pose")
        },
        AnimationConfig {
            additive: true,
            ..clip("pose")
        },
        AnimationConfig {
            reset_to_pose: false,
            ..clip("pose")
        },
    ] {
        actor.play(config);
        actor.step(DT);
        let arm = actor.arm();
        assert_eq!(arm.cache_frame_index, -1);
        assert!(arm.frame_cache.frames.is_empty());
        let cache = &arm.frame_cache.animations["pose"];
        assert!(!cache.cached_frames.iter().any(|&hit| hit));
        assert!(
            cache
                .bone_indices
                .values()
                .chain(cache.slot_indices.values())
                .flatten()
                .all(|&offset| offset == -1)
        );
    }
}

#[test]
fn same_frame_reentry_after_live_mask_weight_and_clip_changes() {
    let mut actor = Actor::new(true);
    actor.play(clip("neutral"));
    actor.step(DT);
    // The live rows still describe neutral when the next clip starts masked.
    let id = actor.play(hand());
    assert_eq!(actor.step(DT), [0.0, 40.0]);
    assert_eq!(actor.arm().cache_frame_index, -1);
    actor.state(id).remove_all_bone_mask();
    assert_eq!(actor.step(DT / 10.0), [20.0, 60.0]);
    let frame = actor.arm().cache_frame_index;
    assert!(frame >= 0);
    let size = actor.arm().frame_cache.frames.len();
    let arm = actor.arm_mut();
    let state = arm.animation.state_mut(id).unwrap();
    state.add_bone_mask("hand", false, &arm.bones);
    state.set_weight(0.5);
    assert_eq!(actor.step(DT / 10.0), [20.0, 40.0]);
    assert_eq!(actor.arm().cache_frame_index, -1);
    actor.state(id).remove_all_bone_mask();
    assert_eq!(actor.step(DT / 10.0), [10.0, 30.0]);
    actor.state(id).set_weight(1.0);
    assert_eq!(actor.step(DT / 10.0), [20.0, 60.0]);
    let arm = actor.arm();
    assert_eq!(arm.cache_frame_index, frame);
    assert_eq!(arm.frame_cache.frames.len(), size);
    let cache = &arm.frame_cache.animations["pose"];
    for bone in &arm.bones {
        assert_eq!(
            bone.cached_frame_indices.as_ref(),
            cache.bone_indices.get(&bone.bone_name)
        );
    }
    for slot in arm.slots.iter() {
        assert_eq!(
            slot.cached_frame_indices.as_ref(),
            cache.slot_indices.get(&slot.slot_name)
        );
    }
}

#[test]
fn fade_out_releases_the_previous_frame_even_when_playback_is_paused() {
    let mut actor = Actor::new(true);
    let id = actor.play(clip("pose"));
    assert_eq!(actor.step(DT), [20.0, 60.0]);
    let size = actor.arm().frame_cache.frames.len();
    actor.state(id).fade_out(0.5, true);
    assert_eq!(actor.step(0.25), [10.0, 30.0]);
    assert_eq!(actor.arm().cache_frame_index, -1);
    assert_eq!(actor.arm().frame_cache.frames.len(), size);
}

// Compare at exactly representable sample times. With caching enabled a
// sub-frame tick may legitimately select an earlier sample of a dynamic curve.
fn compare_tick(cached: &mut Actor, reference: &mut Actor, dt: f64) -> Vec<EventObject> {
    fn matrices(arm: &Armature) -> impl Iterator<Item = [f64; 6]> {
        arm.bones
            .iter()
            .map(|b| &b.global_transform_matrix)
            .chain(arm.slots.iter().map(|s| &s.global_transform_matrix))
            .map(|m| [m.a, m.b, m.c, m.d, m.tx, m.ty])
    }
    cached.step(dt);
    reference.step(dt);
    let (a, b) = (cached.arm(), reference.arm());
    for (actual, expected) in matrices(a).zip(matrices(b)) {
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(x, y)| (x - y).abs() < 1e-8),
            "frame {}: {actual:?} vs {expected:?}",
            a.cache_frame_index
        );
    }
    for (actual, expected) in a.bones.iter().zip(&b.bones) {
        assert_eq!(actual.global_alpha, expected.global_alpha);
    }
    for (actual, expected) in a.slots.iter().zip(&b.slots) {
        assert_eq!(actual.display_index, expected.display_index);
        assert_eq!(actual.draw_rank, expected.draw_rank);
        assert_eq!(actual.global_alpha, expected.global_alpha);
    }
    let dispatched = cached.events.drain();
    assert_eq!(dispatched, reference.events.drain());
    dispatched
}

#[test]
fn dynamic_pose_events_and_z_order_at_matching_sample_times() {
    let mut cached = Actor::new(true);
    let mut reference = Actor::new(false);
    let cached_id = cached.play(clip("curve"));
    let reference_id = reference.play(clip("curve"));
    let mut events = Vec::new();
    let mut ranks = Vec::new();
    for (weight, dt, count) in [(1.0, 0.125, 16), (0.5, 1.0 / 128.0, 128), (1.0, 0.125, 16)] {
        for (actor, id) in [(&mut cached, cached_id), (&mut reference, reference_id)] {
            actor.state(id).set_weight(weight);
            if weight == 0.5 {
                actor.arm_mut().animation.seek("curve", -1, 0.75).unwrap();
                actor.state(id).time_scale = -1.0;
            }
        }
        for _ in 0..count {
            events.extend(compare_tick(&mut cached, &mut reference, dt));
            assert_eq!(cached.arm().cache_frame_index >= 0, weight == 1.0);
            ranks.push(cached.arm().slots[0].draw_rank);
        }
    }
    assert!(ranks.contains(&0) && ranks.contains(&1));
    assert!(
        events
            .iter()
            .any(|e| e.event_type == EventObject::LOOP_COMPLETE)
    );
    for name in ["a", "b"] {
        assert!(events.iter().any(|e| e.name == name));
    }
}

#[test]
fn ticks_inside_one_cache_frame_preserve_event_order_and_slot_order() {
    for direction in [1.0, -1.0] {
        let mut cached = Actor::new(true);
        let mut reference = Actor::new(false);
        for actor in [&mut cached, &mut reference] {
            actor.play(AnimationConfig {
                position: 0.5,
                time_scale: direction,
                ..clip("curve")
            });
        }
        let mut repeated = false;
        for tick in 0..256 {
            let previous = cached.arm().cache_frame_index;
            cached.step(1.0 / 128.0);
            reference.step(1.0 / 128.0);
            let frame = cached.arm().cache_frame_index;
            assert!(frame >= 0);
            repeated |= previous == frame;
            assert_eq!(
                cached.events.drain(),
                reference.events.drain(),
                "tick {tick}"
            );
            assert_eq!(
                cached.arm().slots[0].draw_rank,
                reference.arm().slots[0].draw_rank
            );
        }
        assert!(repeated);
    }
}

#[test]
fn crossfades_leave_and_reenter_a_warm_curve_without_changing_events() {
    let mut cached = Actor::new(true);
    let mut reference = Actor::new(false);
    for actor in [&mut cached, &mut reference] {
        actor.play(clip("curve"));
    }
    for _ in 0..16 {
        compare_tick(&mut cached, &mut reference, 0.125);
    }
    for name in ["neutral", "curve"] {
        for actor in [&mut cached, &mut reference] {
            actor
                .arm_mut()
                .animation
                .fade_in_with_options(name, 0.375, 0, 0, None, AnimationFadeOutMode::All)
                .unwrap();
        }
        for tick in 0..12 {
            compare_tick(&mut cached, &mut reference, 0.125);
            if tick == 0 {
                assert_eq!(cached.arm().cache_frame_index, -1);
            }
        }
        assert!(cached.arm().cache_frame_index >= 0);
    }
}

#[test]
fn masking_out_a_child_after_a_cache_hit_preserves_its_local_pose() {
    for cache in [false, true] {
        let mut actor = Actor::new(cache);
        for clip_name in ["pose", "neutral", "pose"] {
            actor.play(clip(clip_name));
            actor.step(DT);
        }
        let arm = actor.arm_mut();
        let id = arm.animation.last_state().unwrap();
        let state = arm.animation.state_mut(id).unwrap();
        state.add_bone_mask("root", false, &arm.bones);
        state.set_weight(0.5);
        assert_eq!(actor.step(DT / 10.0), [10.0, 50.0], "cache={cache}");
    }
}

#[test]
fn disabled_display_control_keeps_the_previous_slot_display_and_matrix() {
    let sample = |cache| {
        let mut actor = Actor::new(cache);
        for config in [
            clip("curve"),
            clip("neutral"),
            AnimationConfig {
                display_control: false,
                ..clip("curve")
            },
        ] {
            actor.play(config);
            actor.step(0.125);
        }
        let slot = &actor.arm().slots[0];
        (slot.display_index, slot.global_transform_matrix.tx)
    };
    let expected = sample(false);
    assert_eq!(expected.0, 0);
    assert_eq!(sample(true), expected);
}

#[test]
fn a_warm_start_resets_unanimated_bones_before_the_next_cache_miss() {
    for cache in [false, true] {
        let mut actor = Actor::new(cache);
        for name in ["root_only", "pose", "root_only"] {
            actor.play(clip(name));
            actor.step(DT);
        }
        assert_eq!(actor.step(DT), [10.0, 10.0], "cache={cache}");
    }
}

#[test]
fn mask_after_consecutive_hits_restores_all_local_components_from_the_last_frame() {
    let mut actor = Actor::new(true);
    let id = actor.play(clip("curve"));
    actor.step(0.125);
    actor.step(0.125);
    let expected = actor.arm().bones[0].animation_pose;
    for _ in 0..8 {
        actor.step(0.125);
    }
    let arm = actor.arm_mut();
    arm.animation
        .state_mut(id)
        .unwrap()
        .add_bone_mask("hand", false, &arm.bones);
    actor.step(0.125);
    assert_eq!(actor.arm().bones[0].animation_pose, expected);
    assert_ne!(expected.rotation, 0.0);
    assert_ne!(expected.scale_x, 1.0);
}

#[test]
fn a_slot_controlled_by_another_state_keeps_its_own_matrix() {
    let mut actor = Actor::new(true);
    for name in ["curve", "neutral"] {
        actor.play(clip(name));
        actor.step(0.125);
    }
    actor.arm_mut().slots[0].display_controller = Some("other".into());
    actor.play(clip("curve"));
    actor.step(0.125);
    let arm = actor.arm();
    assert!(arm.cache_frame_index >= 0);
    assert_eq!(arm.slots[0].display_index, 0);
    assert_eq!(
        arm.slots[0].global_transform_matrix.tx,
        arm.bones[0].global_transform_matrix.tx
    );
}

#[test]
fn final_and_wrapping_passes_keep_distinct_rows_at_the_same_index() {
    let mut cached = Actor::new(true);
    let mut live = Actor::new(false);
    let twice = AnimationConfig {
        play_times: 2,
        ..clip("curve")
    };
    let mut warm = None;
    for _ in 0..4 {
        cached.play(twice.clone());
        live.play(twice.clone());
        compare_tick(&mut cached, &mut live, 0.75);
        let index = cached.arm().cache_frame_index;
        assert_eq!(index, 18);
        assert_eq!(cached.arm().bones[0].global_transform_matrix.tx, 5.0);
        // A whole period changes only the pass. The playhead returns to
        // the same quantized time but must hold the last key now.
        compare_tick(&mut cached, &mut live, 1.0);
        assert_eq!(cached.arm().cache_frame_index, index);
        assert_eq!(cached.arm().bones[0].global_transform_matrix.tx, 10.0);
        let size = cached.arm().frame_cache.frames.len();
        assert_eq!(*warm.get_or_insert(size), size);
    }
}

#[test]
fn terminal_clip_can_replay_as_an_infinite_loop_and_back() {
    let mut cached = Actor::new(true);
    let mut live = Actor::new(false);
    for plays in [1, 0, 1, 0] {
        let config = AnimationConfig {
            play_times: plays,
            ..clip("curve")
        };
        cached.play(config.clone());
        live.play(config);
        for _ in 0..8 {
            compare_tick(&mut cached, &mut live, 0.125);
            assert!(cached.arm().cache_frame_index >= 0);
        }
    }
}

#[test]
fn flips_and_last_pass_share_storage_only_with_the_same_pose_variant() {
    let mut cached = Actor::new(true);
    let mut live = Actor::new(false);
    let mut size = None;
    for _ in 0..3 {
        for actor in [&mut cached, &mut live] {
            actor.play(AnimationConfig {
                play_times: 2,
                ..clip("curve")
            });
        }
        for _ in 0..15 {
            compare_tick(&mut cached, &mut live, 0.125);
            let frame = cached.arm().cache_frame_index;
            assert!(frame >= 0);
            for (x, y) in [(true, false), (true, true), (false, true), (false, false)] {
                for actor in [&mut cached, &mut live] {
                    actor.arm_mut().set_flip_x(x);
                    actor.arm_mut().set_flip_y(y);
                }
                compare_tick(&mut cached, &mut live, 0.);
                assert_eq!(cached.arm().cache_frame_index, frame);
            }
        }
        let current = cached.arm().frame_cache.frames.len();
        assert_eq!(*size.get_or_insert(current), current);
    }
}

#[test]
fn flipping_after_consecutive_cached_hits_restores_the_current_local_pose() {
    let mut cached = Actor::new(true);
    let mut live = Actor::new(false);
    for _ in 0..2 {
        for actor in [&mut cached, &mut live] {
            actor.play(clip("curve"));
        }
        for _ in 0..6 {
            compare_tick(&mut cached, &mut live, 0.125);
        }
    }
    for actor in [&mut cached, &mut live] {
        actor.arm_mut().set_flip_x(true);
    }
    compare_tick(&mut cached, &mut live, 0.);
    compare_tick(&mut cached, &mut live, 0.125);
}
