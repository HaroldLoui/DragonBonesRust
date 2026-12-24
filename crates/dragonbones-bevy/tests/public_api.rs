//! Exercises the game-facing API without reaching into the Core factory.
#[path = "common/child_rig.rs"]
mod child_rig;

use bevy::{asset::AssetPlugin, prelude::*, time::TimeUpdateStrategy};
use dragonbones_bevy::prelude::*;
use serde_json::json;
use std::time::Duration;

fn app(share: bool, skip: bool) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .add_plugins(TransformPlugin)
        .add_plugins(DragonBonesPlugin)
        .insert_resource(DragonBonesSyncConfig {
            skip_clean_armatures: skip,
        })
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            125,
        )));
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    app
}

fn request(app: &mut App) -> DragonBonesArmature {
    let raw = json!({"name":"actor","version":"5.5","frameRate":24,
    "armature":[{"name":"actor","type":"Armature","frameRate":24,
        "bone":[{"name":"root"},{"name":"leg","parent":"root"},
                {"name":"chest","parent":"root"},{"name":"hand","parent":"chest"}],
        "slot":[{"name":"foot","parent":"leg"},{"name":"weapon","parent":"hand"}],
        "skin":[{"name":"","slot":[
            {"name":"foot","display":[{"name":"tex"}]},
            {"name":"weapon","display":[{"name":"tex"}]}
        ]}],
        "animation":[
            {"name":"idle","duration":24,"playTimes":0},
            {"name":"walk","duration":24,"playTimes":0,"bone":[
                {"name":"leg","translateFrame":[{"duration":24,"x":10}]},
                {"name":"hand","translateFrame":[{"duration":24,"x":2}]}
            ]},
            {"name":"attack","duration":24,"bone":[
                {"name":"leg","translateFrame":[{"duration":24,"x":99}]},
                {"name":"hand","translateFrame":[{"duration":24,"x":20}]}
            ],"frame":[{"duration":6},{"duration":18,"events":[{"name":"hit"}],"sound":[{"name":"clang"}]}]},
            {"name":"empty","duration":0},
            {"name":"curve","duration":24,"playTimes":1,
             "bone":[{"name":"leg","translateFrame":[
                {"duration":12,"x":0,"tweenEasing":0},{"duration":12,"x":20,"tweenEasing":0}
             ]}]}
        ]
    }]});
    child_rig::install(app, &raw)
}

fn status(app: &App, entity: Entity) -> &DragonBonesAnimationStatus {
    app.world()
        .get::<DragonBonesAnimationStatus>(entity)
        .unwrap()
}

fn run(app: &mut App, command: DragonBonesCommand) {
    app.world_mut().write_message(command);
    app.update();
    let failures = messages::<DragonBonesCommandError>(app);
    assert!(failures.is_empty(), "{failures:?}");
}

fn messages<M: Message>(app: &App) -> Vec<&M> {
    app.world()
        .resource::<Messages<M>>()
        .iter_current_update_messages()
        .collect()
}

#[test]
fn play_counts_and_default_clip_work_for_new_and_live_states() {
    let mut app = app(false, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    assert_eq!(status(&app, root).animation_name(), Some("idle"));
    assert_eq!(status(&app, root).current().unwrap().play_times, 0);
    run(&mut app, DragonBonesCommand::play(root, "attack"));
    assert_eq!(status(&app, root).current().unwrap().play_times, 1);
    run(&mut app, DragonBonesCommand::play_loop(root, "attack"));
    let id = status(&app, root).current().unwrap().id;
    assert_eq!(status(&app, root).current().unwrap().play_times, 0);
    run(&mut app, DragonBonesCommand::set_loop(root, 3));
    assert_eq!(status(&app, root).state(id).unwrap().play_times, 3);
    run(&mut app, DragonBonesCommand::set_loop(root, -2));
    assert_eq!(status(&app, root).state(id).unwrap().play_times, 1);
    run(&mut app, DragonBonesCommand::play_once(root, "walk"));
    for _ in 0..7 {
        app.update();
    }
    assert!(status(&app, root).is_completed());
    assert_eq!(status(&app, root).progress(), 1.);
    let events = messages::<DragonBonesEvent>(&app);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.event_type() == DragonBonesEventObject::COMPLETE)
            .count(),
        1
    );
    run(&mut app, DragonBonesCommand::play_default(root));
    assert_eq!(status(&app, root).animation_name(), Some("idle"));
    run(&mut app, DragonBonesCommand::play_loop(root, "empty"));
    let state = status(&app, root).current().unwrap();
    assert_eq!(state.play_times, 1);
    assert!(state.completed);
    assert_eq!(state.progress(), 1.);
    run(&mut app, DragonBonesCommand::set_loop(root, 0));
    assert_eq!(status(&app, root).current().unwrap().play_times, 1);
}

#[test]
fn static_armature_without_a_default_is_ready_with_no_primary_state() {
    let mut app = app(false, true);
    let mut rig = child_rig::chain(2);
    rig["armature"].as_array_mut().unwrap().remove(0);
    rig["armature"][0]["animation"] = json!([]);
    let mut req = child_rig::install(&mut app, &rig);
    req.animation = None;
    let entity = app.world_mut().spawn(req).id();
    app.update();
    assert_eq!(messages::<DragonBonesReadyEvent>(&app)[0].entity, entity);
    assert_eq!(status(&app, entity).progress(), 0.);
    assert!(status(&app, entity).current().is_none());
    assert!(!status(&app, entity).is_completed());
    app.world_mut()
        .write_message(DragonBonesCommand::seek(entity, 1.));
    app.update();
    assert_eq!(
        messages::<DragonBonesCommandError>(&app)[0].kind,
        DragonBonesCommandErrorKind::NoActiveState
    );
}

#[test]
fn events_keep_the_emitting_entity_and_playback_after_a_replay() {
    let mut app = app(true, true);
    let req = request(&mut app);
    let roots = [(); 2].map(|_| app.world_mut().spawn(req.clone()).id());
    app.update();
    for root in roots {
        app.world_mut()
            .write_message(DragonBonesCommand::play_once(root, "attack"));
    }
    app.update();
    let ids = roots.map(|e| status(&app, e).current().unwrap().id);
    assert_ne!(ids[0], ids[1]);
    app.update();
    let events: Vec<_> = messages::<DragonBonesEvent>(&app)
        .into_iter()
        .cloned()
        .collect();
    for (root, id) in roots.into_iter().zip(ids) {
        for name in ["hit", "clang"] {
            let matching: Vec<_> = events
                .iter()
                .filter(|ev| ev.entity == root && ev.event.name == name)
                .collect();
            assert_eq!(matching.len(), 1);
            assert_eq!(matching[0].animation.as_deref(), Some("attack"));
            assert_eq!(matching[0].state_id, Some(id));
            assert_eq!(matching[0].root_entity, root);
        }
    }
    run(&mut app, DragonBonesCommand::play_once(roots[0], "attack"));
    let new = status(&app, roots[0]).current().unwrap().id;
    assert_ne!(new, ids[0]);
    assert!(
        messages::<DragonBonesEvent>(&app)
            .iter()
            .any(|e| e.entity == roots[0]
                && e.state_id == Some(new)
                && e.event_type() == DragonBonesEventObject::START)
    );
    assert!(
        messages::<DragonBonesEvent>(&app)
            .iter()
            .any(|e| e.entity == roots[0]
                && e.state_id == Some(ids[0])
                && e.event_type() == DragonBonesEventObject::FADE_OUT_COMPLETE)
    );
    app.world_mut().entity_mut(roots[0]).despawn();
    app.update();
    let replacement = app.world_mut().spawn(req).id();
    app.update();
    assert_ne!(replacement, roots[0]);
    assert!(events.iter().all(|e| e.entity != replacement));
    app.world_mut()
        .write_message(DragonBonesCommand::seek_state(replacement, ids[0], 0.2));
    app.update();
    assert_eq!(
        messages::<DragonBonesCommandError>(&app)[0].kind,
        DragonBonesCommandErrorKind::StateNotFound
    );
}

fn attack(layer: i32) -> DragonBonesPlayConfig {
    DragonBonesPlayConfig::new("attack")
        .with_play_times(1)
        .with_group("upper")
        .with_layer(layer)
        .with_fade_out_mode(DragonBonesFadeOutMode::SameLayer)
        .with_reset_to_pose(false)
        .with_display_control(false)
        .with_bone_mask("chest", true)
}

fn slot_x(app: &App, entity: Entity, index: usize) -> f32 {
    let slot = app
        .world()
        .get::<DragonBonesInstance>(entity)
        .unwrap()
        .slots[index];
    app.world()
        .get::<GlobalTransform>(slot)
        .unwrap()
        .translation()
        .x
}

#[test]
fn layered_control_masks_and_speed_overrides_survive_pause_and_fades() {
    for share in [true, false] {
        for skip in [true, false] {
            let mut app = app(share, skip);
            let req = request(&mut app);
            let root = app.world_mut().spawn(req).id();
            app.update();
            run(&mut app, DragonBonesCommand::play_loop(root, "walk"));
            let legs = status(&app, root).current().unwrap().id;
            run(
                &mut app,
                DragonBonesCommand::play_config(root, attack(2).with_time_scale(0.5)),
            );
            let upper = status(&app, root).current().unwrap().id;
            assert_ne!(legs, upper);
            assert_eq!(slot_x(&app, root, 0), 10.);
            assert_eq!(slot_x(&app, root, 1), 20.);
            assert_eq!(status(&app, root).in_group("upper").count(), 1);
            assert_eq!(status(&app, root).state(legs).unwrap().effective_speed, 1.);
            run(&mut app, DragonBonesCommand::pause(root));
            run(
                &mut app,
                DragonBonesCommand::set_speed_for(root, DragonBonesTarget::Layer(2), 1.5),
            );
            assert_eq!(status(&app, root).state(upper).unwrap().effective_speed, 0.);
            assert_eq!(status(&app, root).state(upper).unwrap().desired_speed, 1.5);
            run(&mut app, DragonBonesCommand::set_weight(root, upper, 0.5));
            assert_eq!(slot_x(&app, root, 1), 11.);
            run(
                &mut app,
                DragonBonesCommand::remove_bone_mask(root, upper, "hand", false),
            );
            assert_eq!(slot_x(&app, root, 1), 2.);
            run(
                &mut app,
                DragonBonesCommand::add_bone_mask(root, upper, "hand", false),
            );
            assert_eq!(slot_x(&app, root, 1), 11.);
            run(&mut app, DragonBonesCommand::clear_bone_mask(root, upper));
            assert_eq!(slot_x(&app, root, 0), 54.5);
            run(&mut app, DragonBonesCommand::resume(root));
            assert_eq!(
                status(&app, root).state(upper).unwrap().effective_speed,
                1.5
            );
            assert_eq!(status(&app, root).state(legs).unwrap().effective_speed, 1.);
            run(
                &mut app,
                DragonBonesCommand::fade_out_for(
                    root,
                    DragonBonesTarget::Group("upper".into()),
                    0.,
                ),
            );
            app.update();
            assert!(status(&app, root).state(upper).is_none());
            assert_eq!(status(&app, root).current().unwrap().id, legs);
            assert_eq!(slot_x(&app, root, 0), 10.);
            assert_eq!(slot_x(&app, root, 1), 2.);
        }
    }
}

#[test]
fn primary_and_seek_are_chronological_even_with_duplicate_clips() {
    let mut app = app(false, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    run(&mut app, DragonBonesCommand::play_config(root, attack(2)));
    let first = status(&app, root).current().unwrap().id;
    run(&mut app, DragonBonesCommand::play_config(root, attack(1)));
    let second = status(&app, root).current().unwrap().id;
    run(&mut app, DragonBonesCommand::play_config(root, attack(3)));
    let third = status(&app, root).current().unwrap().id;
    run(&mut app, DragonBonesCommand::pause(root));
    run(&mut app, DragonBonesCommand::fade_out_for(root, third, 0.));
    app.update();
    assert_eq!(status(&app, root).current().unwrap().id, second);
    run(&mut app, DragonBonesCommand::seek_progress(root, 0.75));
    assert_eq!(status(&app, root).state(second).unwrap().progress(), 0.75);
    run(&mut app, DragonBonesCommand::seek_state(root, first, 0.25));
    assert_eq!(status(&app, root).state(first).unwrap().progress(), 0.25);
    assert_eq!(status(&app, root).progress(), 0.75);
    assert!(!status(&app, root).is_playing("attack"));
    run(&mut app, DragonBonesCommand::stop(root));
    assert!(status(&app, root).current().unwrap().stopped);
}

#[test]
fn cache_reports_the_effective_rate_and_falls_back_on_the_same_frame() {
    let mut app = app(false, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req.clone()).id();
    app.update();
    run(&mut app, DragonBonesCommand::play_loop(root, "walk"));
    run(
        &mut app,
        DragonBonesCommand::set_cache_frame_rate(root, 24.),
    );
    assert_eq!(status(&app, root).cache_frame_rate(), 24.);
    assert!(status(&app, root).uses_cache());
    let id = status(&app, root).current().unwrap().id;
    run(&mut app, DragonBonesCommand::pause(root));
    run(&mut app, DragonBonesCommand::set_weight(root, id, 0.25));
    assert!(!status(&app, root).uses_cache());
    assert_eq!(slot_x(&app, root, 0), 2.5);
    run(&mut app, DragonBonesCommand::set_weight(root, id, 1.));
    assert!(status(&app, root).uses_cache());
    run(
        &mut app,
        DragonBonesCommand::add_bone_mask(root, id, "leg", false),
    );
    assert!(!status(&app, root).uses_cache());
    run(&mut app, DragonBonesCommand::clear_bone_mask(root, id));
    assert!(status(&app, root).uses_cache());
    let new = app.world_mut().spawn(req).id();
    app.world_mut()
        .write_message(DragonBonesCommand::set_cache_frame_rate(root, 30.));
    app.update();
    assert_eq!(
        messages::<DragonBonesCommandError>(&app)[0].kind,
        DragonBonesCommandErrorKind::CacheRateLocked
    );
    assert_eq!(status(&app, new).cache_frame_rate(), 24.);
    assert_eq!(status(&app, root).cache_frame_rate(), 24.);
}

#[derive(Resource, Default)]
struct Changes(usize);

#[test]
fn unchanged_status_does_not_wake_changed_queries() {
    let mut app = app(false, true);
    app.init_resource::<Changes>().add_systems(
        Update,
        (|q: Query<(), Changed<DragonBonesAnimationStatus>>, mut changes: ResMut<Changes>| {
            changes.0 += q.iter().count();
        })
        .after(DragonBonesSystems::Advance),
    );
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    let buffers = |app: &App| {
        let view = status(app, root);
        (
            view.states().as_ptr(),
            view.current().unwrap().animation.as_ptr(),
        )
    };
    let initial = buffers(&app);
    for _ in 0..12 {
        app.update();
        assert_eq!(buffers(&app), initial);
    }
    run(&mut app, DragonBonesCommand::pause(root));
    let recorded = app.world().resource::<Changes>().0;
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(recorded, app.world().resource::<Changes>().0);
    run(&mut app, DragonBonesCommand::resume(root));
    assert_eq!(buffers(&app), initial);
    assert_eq!(recorded + 1, app.world().resource::<Changes>().0);
}

#[test]
fn loop_policy_refreshes_last_key_without_advancing_or_replaying_actions() {
    for cached in [false, true] {
        let mut app = app(false, true);
        let req = request(&mut app);
        let root = app.world_mut().spawn(req).id();
        app.update();
        if cached {
            run(
                &mut app,
                DragonBonesCommand::set_cache_frame_rate(root, 24.),
            );
        }
        run(&mut app, DragonBonesCommand::play_loop(root, "curve"));
        run(&mut app, DragonBonesCommand::pause(root));
        run(&mut app, DragonBonesCommand::seek(root, 0.75));
        let id = status(&app, root).current().unwrap().id;
        assert_eq!(slot_x(&app, root, 0), 10.);
        run(&mut app, DragonBonesCommand::set_loop(root, -1));
        assert_eq!(status(&app, root).current().unwrap().id, id);
        assert_eq!(status(&app, root).progress(), 0.75);
        assert_eq!(slot_x(&app, root, 0), 20., "cached={cached}");
        run(&mut app, DragonBonesCommand::set_loop(root, 0));
        assert_eq!(slot_x(&app, root, 0), 10.);
        assert!(messages::<DragonBonesEvent>(&app).is_empty());
    }
}

#[test]
fn targeted_commands_validate_the_whole_selection_before_mutation() {
    use DragonBonesCommandErrorKind as Kind;
    let mut app = app(true, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    let initial = status(&app, root).current().unwrap().id;
    let mut cases = vec![
        (
            DragonBonesCommand::play(root, "invalid"),
            Kind::AnimationNotFound,
        ),
        (
            DragonBonesCommand::set_speed(root, f64::NAN),
            Kind::InvalidParameter,
        ),
        (
            DragonBonesCommand::set_weight(root, initial, 2.),
            Kind::InvalidParameter,
        ),
        (
            DragonBonesCommand::seek_progress(root, f64::INFINITY),
            Kind::InvalidParameter,
        ),
        (
            DragonBonesCommand::set_slot_visible(root, "absent", false),
            Kind::SlotNotFound,
        ),
        (
            DragonBonesCommand::replace_skin(root, "missing"),
            Kind::SkinNotFound,
        ),
        (
            DragonBonesCommand::play_config(root, attack(1).with_bone_mask("bad", true)),
            Kind::BoneNotFound,
        ),
        (
            DragonBonesCommand::set_speed_for(root, DragonBonesTarget::Group("none".into()), 0.),
            Kind::StateNotFound,
        ),
        (
            DragonBonesCommand::set_cache_frame_rate(root, -1.),
            Kind::InvalidParameter,
        ),
    ];
    let expected: Vec<_> = cases.iter().map(|(_, kind)| *kind).collect();
    for (command, _) in cases.drain(..) {
        app.world_mut().write_message(command);
    }
    app.update();
    let got: Vec<_> = messages::<DragonBonesCommandError>(&app)
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(got, expected);
    assert_eq!(status(&app, root).current().unwrap().id, initial);
    assert!(status(&app, root).is_playing("idle"));
    assert_eq!(status(&app, root).cache_frame_rate(), 0.);
}

#[test]
fn child_sound_and_cache_belong_to_the_actual_nested_entity() {
    let mut app = app(true, true);
    let mut rig = child_rig::chain(3);
    rig["armature"][2]["animation"] = json!([{"name":"idle","playTimes":0,"duration":24,
        "frame":[{"duration":6},{"duration":18,"sound":[{"name":"bell"}]}]}]);
    let req = child_rig::install(&mut app, &rig);
    let root = app.world_mut().spawn(req).id();
    app.update();
    run(
        &mut app,
        DragonBonesCommand::set_cache_frame_rate(root, 24.),
    );
    let mut found = false;
    for _ in 0..10 {
        app.update();
        if let Some(event) = messages::<DragonBonesEvent>(&app)
            .iter()
            .find(|e| e.event.name == "bell")
        {
            assert_eq!(event.event_type(), DragonBonesEventObject::SOUND_EVENT);
            assert_eq!(event.root_entity, root);
            assert_ne!(event.entity, root);
            let child = status(&app, event.entity);
            assert_eq!(child.animation_name(), Some("idle"));
            assert_eq!(event.state_id, Some(child.current().unwrap().id));
            assert_eq!(child.cache_frame_rate(), 24.);
            found = true;
            break;
        }
    }
    assert!(found);
}

#[test]
fn unsupported_display_replacement_preserves_the_bound_child() {
    let mut app = app(false, true);
    let req = child_rig::install(&mut app, &child_rig::chain(2));
    let root = app.world_mut().spawn(req).id();
    app.update();
    let child = app
        .world_mut()
        .query_filtered::<Entity, With<DragonBonesChildArmature>>()
        .single(app.world())
        .unwrap();
    let id = status(&app, child).current().unwrap().id;
    app.world_mut()
        .write_message(DragonBonesCommand::replace_display(root, "slot", "level1"));
    app.update();
    let errors = messages::<DragonBonesCommandError>(&app);
    assert_eq!(
        errors.len(),
        1,
        "creating a child via replace_display is unsupported"
    );
    assert_eq!(
        errors[0].kind,
        DragonBonesCommandErrorKind::UnsupportedDisplay
    );
    assert_eq!(status(&app, child).current().unwrap().id, id);
    assert_ne!(
        app.world().get::<Visibility>(child),
        Some(&Visibility::Hidden)
    );
}

#[test]
fn invalid_cross_skin_cannot_clear_the_original_slots_or_register_a_page() {
    let mut app = app(true, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    let mut source = child_rig::chain(2);
    source["armature"].as_array_mut().unwrap().remove(0);
    // First the source has no matching slots. Then one matches by name,
    // but the selected skin references a texture missing from its atlas.
    for (slot, expected) in [
        ("unused", DragonBonesCommandErrorKind::UnsupportedSkin),
        ("weapon", DragonBonesCommandErrorKind::TextureNotFound),
    ] {
        let arm = &mut source["armature"][0];
        arm["slot"][0]["name"] = json!(slot);
        arm["skin"][0]["slot"][0]["name"] = json!(slot);
        arm["skin"][0]["slot"][0]["display"][0]["name"] = json!("unavailable");
        let skin = child_rig::install(&mut app, &source);
        app.world_mut()
            .write_message(DragonBonesCommand::replace_skin_from(
                root,
                skin.armature_name,
                "default",
                skin.skeleton,
                vec![skin.atlas],
            ));
        app.update();
        let errors = messages::<DragonBonesCommandError>(&app);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].kind, expected);
        let mut state = bevy::ecs::system::SystemState::<DragonBonesQuery>::new(app.world_mut());
        let db = state.get(app.world()).unwrap();
        for slot in db.slots(root).unwrap() {
            assert_eq!(slot.display_name(0), Some("tex"));
        }
        assert_eq!(
            app.world()
                .get::<DragonBonesTextureStatus>(root)
                .unwrap()
                .pages()
                .len(),
            1
        );
    }
}

#[test]
fn additive_flag_excludes_the_pose_cache_until_a_normal_replay() {
    let mut app = app(false, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    run(
        &mut app,
        DragonBonesCommand::set_cache_frame_rate(root, 24.),
    );
    assert!(status(&app, root).uses_cache());
    run(
        &mut app,
        DragonBonesCommand::play_config(
            root,
            DragonBonesPlayConfig::new("walk").with_additive(true),
        ),
    );
    // Give Core a tick to release the outgoing state. Blending also
    // excludes the cache, so only check the single-state path here.
    app.update();
    assert_eq!(status(&app, root).states().len(), 1);
    assert!(!status(&app, root).uses_cache());
    run(&mut app, DragonBonesCommand::play_loop(root, "walk"));
    app.update();
    assert!(status(&app, root).uses_cache());
}

#[test]
fn cached_flip_refreshes_same_frame_bones_and_unflips_without_contaminating_other_poses() {
    let mut app = app(true, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    run(&mut app, DragonBonesCommand::play_loop(root, "walk"));
    run(
        &mut app,
        DragonBonesCommand::set_cache_frame_rate(root, 24.),
    );
    run(&mut app, DragonBonesCommand::pause(root));
    let original = slot_x(&app, root, 0);
    assert_eq!(original, 10.);
    assert!(status(&app, root).uses_cache());
    for flipped in [true, false, true, false] {
        run(
            &mut app,
            DragonBonesCommand::set_flip(root, Some(flipped), None),
        );
        assert_eq!(
            slot_x(&app, root, 0),
            if flipped { -original } else { original }
        );
        run(&mut app, DragonBonesCommand::seek(root, 0.5));
        assert_eq!(
            slot_x(&app, root, 0),
            if flipped { -original } else { original }
        );
    }
}

#[test]
fn single_reuses_the_existing_state_without_applying_new_start_options() {
    let mut app = app(false, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    run(&mut app, DragonBonesCommand::play_loop(root, "walk"));
    let id = status(&app, root).current().unwrap().id;
    run(
        &mut app,
        DragonBonesCommand::play_config(
            root,
            DragonBonesPlayConfig::new("walk")
                .with_fade_out_mode(DragonBonesFadeOutMode::Single)
                .with_time_scale(2.)
                .with_weight(0.5)
                .with_bone_mask("leg", false)
                .with_play_times(1),
        ),
    );
    let current = status(&app, root).current().unwrap();
    assert_eq!(current.id, id);
    assert_eq!(current.play_times, 0);
    assert_eq!(current.weight, 1.);
    assert_eq!(current.desired_speed, 1.);
    assert_eq!(slot_x(&app, root, 1), 2.);
}

#[test]
fn current_display_and_pivot_follow_overrides_that_share_a_texture() {
    let mut app = app(true, true);
    let mut rig = child_rig::chain(2);
    rig["armature"].as_array_mut().unwrap().remove(0);
    rig["armature"][0]["skin"][0]["slot"][0]["display"] = json!([
        {"name":"left","path":"tex","pivot":{"x":0,"y":0}},
        {"name":"right","path":"tex","pivot":{"x":1,"y":0}}
    ]);
    rig["armature"][0]["skin"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name":"alternate","slot":[{"name":"slot","display":[
                {"name":"center","path":"tex","pivot":{"x":0.5,"y":0}}
            ]}]
        }));
    let req = child_rig::install(&mut app, &rig);
    let root = app.world_mut().spawn(req).id();
    app.update();
    run(
        &mut app,
        DragonBonesCommand::set_cache_frame_rate(root, 24.),
    );
    run(&mut app, DragonBonesCommand::pause(root));
    let mut query = bevy::ecs::system::SystemState::<DragonBonesQuery>::new(app.world_mut());
    for (name, left) in [("left", 0.), ("right", -16.), ("left", 0.)] {
        run(
            &mut app,
            DragonBonesCommand::replace_display(root, "slot", name),
        );
        let db = query.get(app.world()).unwrap();
        let info = db.slots(root).unwrap().next().unwrap();
        assert_eq!(info.display_name(0), Some("left"));
        assert_eq!(info.current_display_name(), Some(name));
        let entity = db.slot_entity(root, "slot").unwrap();
        let mesh = &app.world().get::<Mesh2d>(entity).unwrap().0;
        let mesh = app.world().resource::<Assets<Mesh>>().get(mesh).unwrap();
        let vertices = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert_eq!(vertices[0][0], left);
    }
    run(
        &mut app,
        DragonBonesCommand::replace_display(root, "slot", "right"),
    );
    for (skin, name) in [("alternate", "center"), ("default", "left")] {
        run(&mut app, DragonBonesCommand::replace_skin(root, skin));
        let db = query.get(app.world()).unwrap();
        let info = db.slots(root).unwrap().next().unwrap();
        assert_eq!(info.display_name(0), Some(name));
        assert_eq!(info.current_display_name(), Some(name));
    }
    run(&mut app, DragonBonesCommand::clear_display(root, "slot"));
    let db = query.get(app.world()).unwrap();
    assert_eq!(
        db.slots(root)
            .unwrap()
            .next()
            .unwrap()
            .current_display_name(),
        None
    );
}

#[test]
fn rebuilding_the_same_entity_expires_every_state_handle() {
    let mut app = app(true, true);
    let req = request(&mut app);
    let root = app.world_mut().spawn(req).id();
    app.update();
    let id = status(&app, root).current().unwrap().id;
    let first_slots = app
        .world()
        .get::<DragonBonesInstance>(root)
        .unwrap()
        .slots
        .clone();
    app.world_mut()
        .entity_mut(root)
        .remove::<DragonBonesInstance>();
    app.world_mut()
        .write_message(DragonBonesCommand::seek_state(root, id, 0.75));
    app.update();
    let current = status(&app, root).current().unwrap();
    assert_ne!(current.id, id);
    assert_eq!(current.id.core_id(), id.core_id());
    assert_eq!(
        messages::<DragonBonesCommandError>(&app)[0].kind,
        DragonBonesCommandErrorKind::StateNotFound
    );
    assert!(
        first_slots
            .into_iter()
            .all(|slot| app.world().get_entity(slot).is_err())
    );
    assert!(current.current_time < 0.5);
}

#[test]
fn initial_authored_speed_survives_pause_and_resume() {
    let mut app = app(false, true);
    let mut rig = child_rig::chain(2);
    rig["armature"].as_array_mut().unwrap().remove(0);
    rig["armature"][0]["animation"][0]["scale"] = json!(2.);
    let req = child_rig::install(&mut app, &rig);
    let root = app.world_mut().spawn(req).id();
    app.update();
    let row = status(&app, root).current().unwrap();
    assert_eq!(row.effective_speed, 0.5);
    assert_eq!(row.desired_speed, 0.5);
    run(&mut app, DragonBonesCommand::pause(root));
    let row = status(&app, root).current().unwrap();
    assert_eq!(row.desired_speed, 0.5);
    assert_eq!(row.effective_speed, 0.);
    run(&mut app, DragonBonesCommand::resume(root));
    assert_eq!(status(&app, root).current().unwrap().effective_speed, 0.5);
}
