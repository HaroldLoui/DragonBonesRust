//! End-to-end tests for child-armature slot displays.
//!
//! No shipped asset uses an armature display, so this test drives a synthetic
//! skeleton with nested armatures through the adapter.
//!
//! - core builds the child armature (`BaseFactory::_buildChildArmature`) and
//!   links it from the slot display;
//! - the adapter spawns a nested root entity under the owning slot entity, and
//!   the child armature's world matrix is the owning slot's world matrix;
//! - despawning the parent releases the whole subtree's meshes/materials.

#[path = "common/child_rig.rs"]
mod child_rig;

use bevy::asset::{AssetApp, AssetPlugin};
use bevy::prelude::*;
use bevy::time::Virtual;
use bevy::transform::TransformPlugin;
use dragonbones_bevy::{
    DragonBonesArmature, DragonBonesChildArmature, DragonBonesEvent, DragonBonesInstance,
    DragonBonesPlugin, DragonBonesRuntime, DragonBonesSlot, DragonBonesSlotVisual,
    DragonBonesSorting, DragonBonesSyncConfig, DragonBonesSystems, SlotRenderKind, slot_z,
};
use serde_json::{Value, json};

/// Parent slot with two armature displays: a slot shows exactly one display at
/// a time, so only the selected child armature may be visible.
fn dual_display_skeleton_json() -> Value {
    json!({
        "frameRate": 24,
        "name": "SyntheticDual",
        "version": "5.5",
        "compatibleVersion": "5.5",
        "armature": [
            {
                "type": "Armature",
                "frameRate": 24,
                "name": "Parent",
                "aabb": { "x": 0, "y": 0, "width": 40, "height": 40 },
                "bone": [{ "name": "root" }],
                "slot": [{ "name": "ps", "parent": "root" }],
                "skin": [{
                    "name": "",
                    "slot": [{
                        "name": "ps",
                        "display": [
                            { "type": "armature", "name": "ChildA", "inheritAnimation": true },
                            { "type": "armature", "name": "ChildB", "inheritAnimation": true }
                        ]
                    }]
                }],
                "animation": [{
                    "duration": 1,
                    "playTimes": 0,
                    "name": "idle",
                    "bone": [{ "name": "root" }]
                }]
            },
            {
                "type": "Armature",
                "frameRate": 24,
                "name": "ChildA",
                "aabb": { "x": 0, "y": 0, "width": 20, "height": 20 },
                "bone": [{ "name": "root" }],
                "slot": [{ "name": "cs", "parent": "root" }],
                "skin": [{
                    "name": "",
                    "slot": [{
                        "name": "cs",
                        "display": [{ "type": "image", "name": "tex", "transform": { "x": 0, "y": 0 } }]
                    }]
                }],
                "animation": [{
                    "duration": 1,
                    "playTimes": 0,
                    "name": "idle",
                    "bone": [{ "name": "root" }]
                }]
            },
            {
                "type": "Armature",
                "frameRate": 24,
                "name": "ChildB",
                "aabb": { "x": 0, "y": 0, "width": 20, "height": 20 },
                "bone": [{ "name": "root" }],
                "slot": [{ "name": "cs", "parent": "root" }],
                "skin": [{
                    "name": "",
                    "slot": [{
                        "name": "cs",
                        "display": [{ "type": "image", "name": "tex", "transform": { "x": 0, "y": 0 } }]
                    }]
                }],
                "animation": [{
                    "duration": 1,
                    "playTimes": 0,
                    "name": "idle",
                    "bone": [{ "name": "root" }]
                }]
            }
        ]
    })
}

#[derive(Resource, Default)]
struct Collected(Vec<DragonBonesEvent>);

fn collect_events(mut reader: MessageReader<DragonBonesEvent>, mut collected: ResMut<Collected>) {
    for event in reader.read() {
        collected.0.push(event.clone());
    }
}

fn take_events(app: &mut App) -> Vec<DragonBonesEvent> {
    std::mem::take(&mut app.world_mut().resource_mut::<Collected>().0)
}

fn app_with_child_rig() -> (App, Entity) {
    app_with_rig(child_rig::chain(2), Transform::from_xyz(10.0, 20.0, 0.0))
}

fn app_with_rig(data: Value, transform: Transform) -> (App, Entity) {
    build_rig(data, transform, false, true)
}

fn build_rig(data: Value, transform: Transform, share: bool, skip: bool) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .init_asset::<Mesh>()
        // Real transform propagation so the parent root's Transform reaches its
        // GlobalTransform (the adapter reads the root GT).
        .add_plugins(TransformPlugin)
        .add_plugins(DragonBonesPlugin);
    app.init_resource::<Collected>();
    app.add_systems(Update, collect_events.after(DragonBonesSystems::Advance));

    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    app.world_mut()
        .resource_mut::<DragonBonesSyncConfig>()
        .skip_clean_armatures = skip;
    let request = child_rig::install(&mut app, &data);
    let root = app.world_mut().spawn((request, transform)).id();
    app.update();
    (app, root)
}

fn child_armature_root(app: &mut App) -> (Entity, Entity, dragonbones_core::armature::ArmatureIdx) {
    let mut query = app
        .world_mut()
        .query::<(Entity, &DragonBonesChildArmature, &DragonBonesInstance)>();
    let (entity, child, instance) = query
        .iter(app.world())
        .next()
        .expect("adapter spawns the child armature root");
    (entity, child.parent_slot, instance.armature)
}

#[test]
fn child_armature_is_spawned_under_the_parent_slot_and_posed() {
    let (mut app, parent_root) = app_with_child_rig();
    let parent_instance = app
        .world()
        .get::<DragonBonesInstance>(parent_root)
        .expect("parent instance");
    let parent_slot = parent_instance.slots[0];
    let (child_root, child_parent_slot, _child_armature) = child_armature_root(&mut app);
    assert_eq!(
        child_parent_slot, parent_slot,
        "child armature root is parented to the slot entity that displays it"
    );

    // The child root itself sits at the owning slot's world matrix.
    let child_global = app
        .world()
        .get::<GlobalTransform>(child_root)
        .expect("child root GT")
        .affine();
    assert!((child_global.translation.x - 10.0).abs() < 1e-5);
    assert!((child_global.translation.y - 20.0).abs() < 1e-5);

    // Its slot is rendered at the same place (identity slot matrices in this
    // synthetic rig).
    let child_instance = app
        .world()
        .get::<DragonBonesInstance>(child_root)
        .expect("child instance");
    assert_eq!(child_instance.slots.len(), 1);
    let slot_global = app
        .world()
        .get::<GlobalTransform>(child_instance.slots[0])
        .expect("child slot GT")
        .affine();
    assert!((slot_global.translation.x - 10.0).abs() < 1e-5);
    assert!((slot_global.translation.y - 20.0).abs() < 1e-5);

    // Parent slot displays an armature, so the child armature inherits
    // visibility from the root (and is inherited-visible).
    assert!(matches!(
        *app.world()
            .get::<Visibility>(child_root)
            .expect("child root visibility"),
        Visibility::Inherited
    ));
}

#[test]
fn despawning_the_parent_releases_the_child_armature_assets() {
    let (mut app, parent_root) = app_with_child_rig();
    // Parent slot + child slot meshes/materials are alive.
    assert!(app.world().resource::<Assets<Mesh>>().len() >= 2);

    app.world_mut().entity_mut(parent_root).despawn();
    app.update();

    assert_eq!(
        app.world().resource::<Assets<Mesh>>().len(),
        0,
        "child armature meshes are released with the parent"
    );
    assert_eq!(
        app.world()
            .resource::<Assets<dragonbones_bevy::DragonBonesMaterial>>()
            .len(),
        0,
        "child armature materials are released with the parent"
    );
    let mut query = app.world_mut().query::<&DragonBonesChildArmature>();
    assert_eq!(
        query.iter(app.world()).count(),
        0,
        "child root entity is despawned with the parent"
    );
}

fn app_with_dual_display_rig() -> (App, Entity) {
    let (mut app, root) = app_with_rig(dual_display_skeleton_json(), Transform::default());
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    (app, root)
}

fn child_roots_by_name(app: &mut App) -> std::collections::HashMap<String, Entity> {
    let roots: Vec<(Entity, dragonbones_core::armature::ArmatureIdx)> = {
        let mut query = app
            .world_mut()
            .query::<(Entity, &DragonBonesChildArmature, &DragonBonesInstance)>();
        query
            .iter(app.world())
            .map(|(entity, _child, instance)| (entity, instance.armature))
            .collect()
    };
    let runtime = app
        .world()
        .get_non_send::<DragonBonesRuntime>()
        .expect("runtime resource");
    roots
        .into_iter()
        .map(|(entity, armature)| {
            let name = runtime.factory.armatures[armature.index()]
                .as_ref()
                .expect("live child armature")
                .armature_data()
                .name
                .clone();
            (name, entity)
        })
        .collect()
}

fn slot_visibility(app: &App, entity: Entity) -> Visibility {
    *app.world()
        .get::<Visibility>(entity)
        .expect("slot visibility")
}

#[test]
fn only_the_currently_selected_armature_display_is_visible() {
    let (mut app, parent_root) = app_with_dual_display_rig();
    let parent_instance = app
        .world()
        .get::<DragonBonesInstance>(parent_root)
        .expect("parent instance");
    let parent_armature = parent_instance.armature;
    let slot_entity = parent_instance.slots[0];
    let slot_idx = app
        .world()
        .get::<dragonbones_bevy::DragonBonesSlot>(slot_entity)
        .expect("parent slot")
        .slot;

    let children = child_roots_by_name(&mut app);
    assert_eq!(children.len(), 2, "both child armatures are spawned");
    let child_a = children["ChildA"];
    let child_b = children["ChildB"];
    assert!(matches!(
        slot_visibility(&app, child_a),
        Visibility::Inherited
    ));
    assert!(matches!(slot_visibility(&app, child_b), Visibility::Hidden));

    // Switch the slot to its second armature display (the official setter only
    // records the index; the next armature advance resolves the new display).
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .expect("runtime resource");
        let armature = runtime.factory.armatures[parent_armature.index()]
            .as_mut()
            .expect("live parent armature");
        let slot = armature
            .slots
            .iter_mut()
            .find(|slot| slot.idx == slot_idx)
            .expect("parent slot");
        slot.set_display_index(1, false);
        // Slot updates only run when the cache frame index changes, so advance a
        // full frame (the virtual clock is paused, hence the explicit step).
        runtime.factory.advance_one(parent_armature, 1.0 / 24.0);
    }
    app.update();

    assert!(
        matches!(slot_visibility(&app, child_b), Visibility::Inherited),
        "switching display shows the newly selected child armature"
    );
    assert!(
        matches!(slot_visibility(&app, child_a), Visibility::Hidden),
        "the previously selected child armature is hidden, not frozen in place"
    );
}

#[test]
fn despawning_the_child_root_alone_releases_its_subtree_and_keeps_the_parent() {
    let (mut app, parent_root) = app_with_child_rig();
    let parent_instance = app
        .world()
        .get::<DragonBonesInstance>(parent_root)
        .expect("parent instance");
    let parent_slots = parent_instance.slots.clone();
    let (child_root, _parent_slot, _child_armature) = child_armature_root(&mut app);

    let meshes_before = app.world().resource::<Assets<Mesh>>().len();
    assert_eq!(meshes_before, 2, "parent slot + child slot");

    app.world_mut().entity_mut(child_root).despawn();
    app.update();

    assert!(
        app.world().get_entity(child_root).is_err(),
        "child root is gone"
    );
    assert!(
        app.world()
            .get::<DragonBonesInstance>(parent_root)
            .is_some(),
        "the parent armature keeps running"
    );
    for slot in &parent_slots {
        assert!(
            app.world().get_entity(*slot).is_ok(),
            "parent slots are untouched"
        );
    }
    assert_eq!(
        app.world().resource::<Assets<Mesh>>().len(),
        1,
        "the child armature's meshes are released"
    );
    {
        let runtime = app
            .world()
            .get_non_send::<DragonBonesRuntime>()
            .expect("runtime resource");
        assert_eq!(
            runtime.bound_armature_count(),
            1,
            "only the parent binding remains registered"
        );
    }

    // The core child armature stays alive (the parent slot still displays it),
    // and despawning the parent still cleans everything up.
    app.world_mut().entity_mut(parent_root).despawn();
    app.update();
    assert_eq!(app.world().resource::<Assets<Mesh>>().len(), 0);
}

#[test]
fn child_armature_events_are_forwarded() {
    let (mut app, _) = app_with_child_rig();
    let (_, _, child) = child_armature_root(&mut app);
    let _ = take_events(&mut app);

    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .expect("runtime resource");
        let armature = runtime.factory.armature_mut(child);
        armature.animation.stop(None);
        assert!(
            armature.animation.play(Some("idle"), 1).is_some(),
            "child idle animation exists"
        );
    }
    app.world_mut()
        .resource_mut::<bevy::time::Time>()
        .advance_by(std::time::Duration::from_secs_f64(1.25));
    app.update();

    let events = take_events(&mut app);
    assert!(
        events.iter().any(|event| event.armature == child),
        "child events must carry the child armature index: {:?}",
        events
            .iter()
            .map(|event| (event.armature, event.event_type()))
            .collect::<Vec<_>>()
    );
    assert!(
        events.iter().any(|event| {
            event.armature == child
                && matches!(
                    event.event_type(),
                    dragonbones_core::event::EventObject::START
                        | dragonbones_core::event::EventObject::COMPLETE
                )
        }),
        "child start/complete event must reach Bevy: {:?}",
        events
            .iter()
            .map(|event| (event.armature, event.event_type()))
            .collect::<Vec<_>>()
    );
}

fn translation(app: &App, entity: Entity) -> Vec3 {
    app.world()
        .get::<GlobalTransform>(entity)
        .unwrap()
        .translation()
}

#[test]
fn stationary_sorting_change_reaches_every_level_once_and_preserves_the_game_root() {
    let mut rig = child_rig::chain(3);
    for level in rig["armature"].as_array_mut().unwrap() {
        level["bone"][0]["transform"] = json!({"x":3});
        // Give the displayed slot a nonzero draw rank at each level.
        level["slot"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"name":"back","parent":"root"}));
    }
    let (mut app, first) = app_with_rig(rig, Transform::default());
    let request = app
        .world()
        .get::<DragonBonesArmature>(first)
        .unwrap()
        .clone();
    let transform = Transform::from_xyz(10.0, 20.0, 5.0).with_scale(Vec3::new(2.0, -2.0, 3.0));
    let root = app.world_mut().spawn((request, transform)).id();
    app.update();
    let index = app
        .world()
        .get::<DragonBonesInstance>(root)
        .unwrap()
        .armature;
    assert_ne!(index.index(), 0);
    let children = descendant_chain(&mut app, root);
    assert_eq!(children.len(), 2);
    for (skip, step) in [
        (true, 0.5),
        (true, 0.5),
        (false, -0.25),
        (true, 0.75),
        (true, 0.0),
    ] {
        app.world_mut()
            .resource_mut::<DragonBonesSyncConfig>()
            .skip_clean_armatures = skip;
        app.world_mut()
            .resource_mut::<DragonBonesSorting>()
            .armature_z_step = step;
        app.world_mut().run_schedule(PostUpdate);
        assert_eq!(*app.world().get::<Transform>(root).unwrap(), transform);
        assert_eq!(translation(&app, root), transform.translation);
        let mut expected = transform.translation;
        expected.z += step * index.index() as f32;
        for entity in [root, children[0], children[1]] {
            if entity != root {
                assert!(translation(&app, entity).abs_diff_eq(expected, 1e-5));
            }
            let slot = app
                .world()
                .get::<DragonBonesInstance>(entity)
                .unwrap()
                .slots[1];
            expected.x += 6.0;
            expected.z += slot_z(1);
            let actual = translation(&app, slot);
            assert!(actual.abs_diff_eq(expected, 1e-5), "{actual} vs {expected}");
        }
    }

    // Moving the game root while cancelling that move in the sorting offset
    // keeps the effective affine identical. Propagation still rewrites slots.
    let slot = app.world().get::<DragonBonesInstance>(root).unwrap().slots[1];
    let before = translation(&app, slot);
    app.world_mut()
        .get_mut::<Transform>(root)
        .unwrap()
        .translation
        .z += index.index() as f32;
    app.world_mut()
        .resource_mut::<DragonBonesSorting>()
        .armature_z_step = -1.0;
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(translation(&app, slot), before);
}

fn descendant_chain(app: &mut App, mut parent: Entity) -> Vec<Entity> {
    let mut query = app
        .world_mut()
        .query::<(Entity, &DragonBonesChildArmature)>();
    let mut chain = Vec::new();
    loop {
        let id = app
            .world()
            .get::<DragonBonesInstance>(parent)
            .unwrap()
            .armature;
        let Some((child, _)) = query.iter(app.world()).find(|(_, link)| link.parent == id) else {
            return chain;
        };
        chain.push(child);
        parent = child;
    }
}

#[test]
fn display_switch_uses_the_new_coordinate_space_on_first_sync() {
    for share in [false, true] {
        for skip in [false, true] {
            check_display_switch(share, skip);
        }
    }
}

fn check_display_switch(share: bool, skip: bool) {
    let mut rig = child_rig::chain(2);
    rig["armature"][1]["skin"][0]["slot"][0]["display"] = json!([
        {"type":"image", "name":"tex", "transform":{"x":13}},
        {"type":"mesh", "name":"tex", "vertices":[0,0, 8,0, 0,8],
         "uvs":[0,0, 1,0, 0,1], "triangles":[0,1,2],
         "weights":[1,0,1, 1,0,1, 1,0,1],
         "slotPose":[1,0,0,1,0,0], "bonePose":[0,1,0,0,1,0,0]}
    ]);
    let transform = Transform::from_xyz(4.0, 5.0, 0.0).with_scale(Vec3::new(2.0, -2.0, 1.0));
    let (mut app, root) = build_rig(rig, transform, share, skip);
    let (child, _, id) = child_armature_root(&mut app);
    let entity = app.world().get::<DragonBonesInstance>(child).unwrap().slots[0];
    let slot = app.world().get::<DragonBonesSlot>(entity).unwrap().slot;
    let request = app
        .world()
        .get::<DragonBonesArmature>(root)
        .unwrap()
        .clone();
    let other = app.world_mut().spawn(request).id();
    app.update();
    let peer = descendant_chain(&mut app, other)[0];
    let peer_slot = app.world().get::<DragonBonesInstance>(peer).unwrap().slots[0];
    let mesh = |app: &App, entity| app.world().get::<Mesh2d>(entity).unwrap().0.id();
    let original = mesh(&app, peer_slot);
    assert_eq!(mesh(&app, entity) == original, share);
    let image_x = 4.0 + 2.0 * 13.0;
    assert_eq!(translation(&app, entity).x, image_x);
    for (display, kind, x) in [
        (1, SlotRenderKind::ArmatureSpace, 4.0),
        (0, SlotRenderKind::Local, image_x),
        (-1, SlotRenderKind::Empty, 4.0),
        (0, SlotRenderKind::Local, image_x),
        (1, SlotRenderKind::ArmatureSpace, 4.0),
        (-1, SlotRenderKind::Empty, 4.0),
    ] {
        {
            let mut runtime = app
                .world_mut()
                .get_non_send_mut::<DragonBonesRuntime>()
                .unwrap();
            runtime.factory.armature_mut(id).slots[slot.index()].set_display_index(display, false);
            runtime.factory.advance_one(id, 0.0);
        }
        for _ in 0..2 {
            app.world_mut().run_schedule(PostUpdate);
            assert_eq!(
                app.world()
                    .get::<DragonBonesSlotVisual>(entity)
                    .unwrap()
                    .kind,
                kind
            );
            assert_ne!(mesh(&app, entity), original);
            assert_eq!(mesh(&app, peer_slot), original);
            assert_eq!(
                app.world()
                    .resource::<Assets<Mesh>>()
                    .get(original)
                    .unwrap()
                    .count_vertices(),
                4
            );
            assert_eq!(translation(&app, entity).x, x);
            assert_eq!(
                slot_visibility(&app, entity) == Visibility::Hidden,
                display < 0
            );
        }
    }
}

#[test]
fn hidden_or_invalid_parent_slot_cannot_reuse_a_visible_child() {
    let (mut app, parent_root) = app_with_child_rig();
    let (child, slot, _) = child_armature_root(&mut app);
    let link = *app.world().get::<DragonBonesChildArmature>(child).unwrap();
    let slot_id = app.world().get::<DragonBonesSlot>(slot).unwrap().slot;
    for visible in [false, true] {
        app.world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap()
            .factory
            .armature_mut(link.parent)
            .slots[slot_id.index()]
        .visible = visible;
        app.world_mut().run_schedule(PostUpdate);
        assert_eq!(
            slot_visibility(&app, child) == Visibility::Inherited,
            visible
        );
    }
    let foreign_slot = app.world().get::<DragonBonesInstance>(child).unwrap().slots[0];
    for target in [parent_root, foreign_slot, slot] {
        app.world_mut()
            .get_mut::<DragonBonesChildArmature>(child)
            .unwrap()
            .parent_slot = target;
        app.world_mut().run_schedule(PostUpdate);
        assert_eq!(
            slot_visibility(&app, child) == Visibility::Inherited,
            target == slot
        );
    }
}

#[test]
fn a_recycled_armature_index_gets_fresh_transforms_and_visibility() {
    for share in [false, true] {
        check_recycled_armature(share);
    }
}

fn check_recycled_armature(share: bool) {
    let (mut app, root) = build_rig(child_rig::chain(2), Transform::default(), share, true);
    let request = app
        .world()
        .get::<DragonBonesArmature>(root)
        .unwrap()
        .clone();
    let index = app
        .world()
        .get::<DragonBonesInstance>(root)
        .unwrap()
        .armature;
    *app.world_mut().get_mut::<Visibility>(root).unwrap() = Visibility::Hidden;
    app.world_mut().run_schedule(PostUpdate);
    app.world_mut().entity_mut(root).despawn();
    // Rebuild immediately, then once more after the recycle queue has flushed.
    let interim = app.world_mut().spawn(request.clone()).id();
    app.update();
    app.world_mut().entity_mut(interim).despawn();
    let next = app
        .world_mut()
        .spawn((request, Transform::from_xyz(8.0, 3.0, 2.0)))
        .id();
    app.update();
    assert_eq!(
        app.world()
            .get::<DragonBonesInstance>(next)
            .unwrap()
            .armature,
        index
    );
    let (child, _, _) = child_armature_root(&mut app);
    assert_eq!(slot_visibility(&app, child), Visibility::Inherited);
    assert_eq!(translation(&app, child), Vec3::new(8.0, 3.0, 2.0));
}

#[test]
fn shared_child_candidates_release_each_slot_once_even_when_the_instance_is_removed() {
    let (mut app, parent) = build_rig(
        dual_display_skeleton_json(),
        Transform::default(),
        true,
        true,
    );
    let children = child_roots_by_name(&mut app);
    let handle = |app: &App, name: &str| {
        let slot = app
            .world()
            .get::<DragonBonesInstance>(children[name])
            .unwrap()
            .slots[0];
        app.world().get::<Mesh2d>(slot).unwrap().0.id()
    };
    let shared = handle(&app, "ChildA");
    assert_eq!(handle(&app, "ChildB"), shared);
    app.world_mut().entity_mut(children["ChildB"]).despawn();
    app.update();
    assert!(app.world().resource::<Assets<Mesh>>().contains(shared));
    app.world_mut()
        .entity_mut(parent)
        .remove::<(DragonBonesArmature, DragonBonesInstance)>();
    app.update();
    assert!(app.world().get_entity(parent).is_ok());
    assert!(app.world().get_entity(children["ChildA"]).is_err());
    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
    let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
    assert_eq!(runtime.bound_armature_count(), 0);
    assert!(runtime.factory.armatures.iter().all(Option::is_none));
}

#[test]
fn shared_quads_follow_slot_identity_when_draw_order_changes() {
    let mut rig = child_rig::chain(2);
    let arm = &mut rig["armature"][0];
    arm["slot"] = json!([
        {"name":"a","parent":"root","zIndex":1},
        {"name":"b","parent":"root"},
        {"name":"mesh","parent":"root","zIndex":2}
    ]);
    arm["skin"][0]["slot"] = json!([
        {"name":"a","display":[{"type":"image","name":"tex"}]},
        {"name":"b","display":[{"type":"image","name":"tex"}]},
        {"name":"mesh","display":[{"type":"mesh","name":"tex",
          "vertices":[-8,-8,8,-8,8,8,-8,8], "uvs":[0,0,1,0,1,1,0,1],
          "triangles":[0,1,2,0,2,3]}]}
    ]);
    let (mut app, root) = build_rig(rig, Transform::default(), true, true);
    let instance = app.world().get::<DragonBonesInstance>(root).unwrap();
    let id = instance.armature;
    let [b, a, geometry] = instance.slots[..] else {
        panic!("expected three slots")
    };
    assert_eq!(
        app.world().get::<DragonBonesSlot>(a).unwrap().slot.index(),
        0
    );
    let mesh = |app: &App, e| app.world().get::<Mesh2d>(e).unwrap().0.id();
    let shared = mesh(&app, b);
    assert_eq!(mesh(&app, a), shared);
    assert_ne!(mesh(&app, geometry), shared);
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap();
        let arm = runtime.factory.armature_mut(id);
        arm.animation.reset();
        arm.slots[0].z_index = -1.0;
        arm.z_index_dirty = true;
        arm.slots[0].blend_mode = dragonbones_core::core::enums::BlendMode::Add;
        runtime.factory.advance_one(id, 0.);
    }
    app.world_mut().run_schedule(PostUpdate);
    assert!(translation(&app, a).z < translation(&app, b).z);
    assert_eq!(mesh(&app, a), shared);
    assert_eq!(mesh(&app, b), shared);
    // Color offset is baked into the mesh vertex attribute, so changing it
    // makes slot `a` private without splitting the shared Add material.
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .factory
        .armature_mut(id)
        .slots[0]
        .color_transform
        .red_offset = 0.25;
    app.world_mut().run_schedule(PostUpdate);
    let private = mesh(&app, a);
    assert_ne!(private, shared);
    assert_eq!(mesh(&app, b), shared);
    assert_eq!(
        app.world()
            .resource::<Assets<dragonbones_bevy::DragonBonesMaterial>>()
            .len(),
        2
    );
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .factory
        .armature_mut(id)
        .slots[0]
        .base
        .global_alpha = 0.25;
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(mesh(&app, a), private);
    assert_eq!(mesh(&app, b), shared);
    app.world_mut().entity_mut(root).despawn();
    app.update();
    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
    assert!(
        app.world()
            .resource::<Assets<dragonbones_bevy::DragonBonesMaterial>>()
            .is_empty()
    );
}

#[test]
fn sign_changes_in_a_bone_and_its_slot_cannot_cancel_out() {
    let (mut app, parent) = app_with_rig(child_rig::chain(2), Transform::default());
    let child = descendant_chain(&mut app, parent)[0];
    let instance = app.world().get::<DragonBonesInstance>(child).unwrap();
    let id = instance.armature;
    let slot = instance.slots[0];

    // Flipping both signs changes two fields in each matrix. Flipping one
    // still changes two fields across the bone and slot matrices together.
    for (x, y) in [(5., 7.), (-5., -7.), (-5., 7.), (5., -7.)] {
        {
            let mut runtime = app
                .world_mut()
                .get_non_send_mut::<DragonBonesRuntime>()
                .unwrap();
            let arm = runtime.factory.armature_mut(id);
            arm.animation.reset();
            arm.bones[0].offset.x = x;
            arm.bones[0].offset.y = y;
            arm.bones[0].invalid_update();
            runtime.factory.advance_one(id, 0.);
            let matrix = runtime.factory.armature(id).slots[0].global_transform_matrix;
            assert_eq!((matrix.tx, matrix.ty), (x, y));
        }
        app.world_mut().run_schedule(PostUpdate);
        assert_eq!(
            translation(&app, slot).truncate(),
            Vec2::new(x as f32, y as f32)
        );
    }
}

#[test]
fn batched_removals_preserve_surviving_trees_and_release_each_slot_once() {
    for share in [false, true] {
        let (mut app, survivor) = build_rig(child_rig::chain(3), Transform::default(), share, true);
        let request = app
            .world()
            .get::<DragonBonesArmature>(survivor)
            .unwrap()
            .clone();
        let roots: Vec<_> = (0..12)
            .map(|_| app.world_mut().spawn(request.clone()).id())
            .collect();
        app.update();
        let leaf = descendant_chain(&mut app, survivor)[1];
        let leaf_slot = app.world().get::<DragonBonesInstance>(leaf).unwrap().slots[0];
        let image = app.world().get::<Mesh2d>(leaf_slot).unwrap().0.id();

        // Some descendants emit their own removal notifications. Removing
        // just the instance from other roots leaves the subtree to cleanup.
        for (i, root) in roots.into_iter().enumerate() {
            if i % 2 == 0 {
                app.world_mut().entity_mut(root).despawn();
            } else {
                app.world_mut()
                    .entity_mut(root)
                    .remove::<(DragonBonesArmature, DragonBonesInstance)>();
            }
        }
        app.update();
        app.update();
        let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
        assert_eq!(runtime.bound_armature_count(), 3);
        assert_eq!(runtime.factory.armatures.iter().flatten().count(), 3);
        let meshes = app.world().resource::<Assets<Mesh>>();
        assert_eq!(meshes.len(), 3);
        assert!(meshes.contains(image));
        assert_eq!(app.world().get::<Mesh2d>(leaf_slot).unwrap().0.id(), image);

        app.world_mut().entity_mut(survivor).despawn();
        app.update();
        assert!(app.world().resource::<Assets<Mesh>>().is_empty());
        assert!(
            app.world()
                .resource::<Assets<dragonbones_bevy::DragonBonesMaterial>>()
                .is_empty()
        );
        let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
        assert!(runtime.factory.data_map.is_empty() && runtime.factory.atlas_map.is_empty());
    }
}
