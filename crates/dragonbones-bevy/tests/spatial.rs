//! World-space queries use Bevy entities, including for logical displays
//! which have no renderable mesh.
#[path = "common/child_rig.rs"]
mod child_rig;

use bevy::asset::AssetPlugin;
use bevy::ecs::system::SystemState;
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;
use serde_json::{Value, json};

fn setup(rig: &Value, transform: Transform) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .add_plugins(TransformPlugin)
        .add_plugins(DragonBonesPlugin);
    let request = child_rig::install(&mut app, rig);
    let root = app.world_mut().spawn((request, transform)).id();
    app.update();
    (app, root)
}

fn rig_with_bounds(shape: &str) -> Value {
    let mut rig = child_rig::chain(2);
    rig["armature"].as_array_mut().unwrap().remove(0);
    rig["armature"][0]["skin"][0]["slot"][0]["display"] = json!([{
        "name":"zone","type":"boundingBox","subType":shape,
        "width":10,"height":8,"vertices":[-5,-4,5,-4,5,4,-5,4],
        "transform":{"x":3,"y":-2}
    }]);
    rig
}

fn close(actual: Vec2, expected: Vec2) {
    assert!(
        actual.distance(expected) < 0.002,
        "got {actual}, expected {expected}"
    );
}

#[test]
fn queries_follow_reflection_rotation_and_nonuniform_scale() {
    for shape in ["rectangle", "ellipse", "polygon"] {
        let rig = rig_with_bounds(shape);
        let transform = Transform::from_xyz(11., 27., 5.)
            .with_scale(Vec3::new(-1.5, 2., 1.))
            .with_rotation(Quat::from_rotation_z(0.37));
        let (mut app, root) = setup(&rig, transform);
        let mut state = SystemState::<DragonBonesQuery>::new(app.world_mut());
        let query = state.get(app.world()).unwrap();
        let world = |p: Vec2| transform.transform_point(p.extend(0.)).truncate();
        let center = Vec2::new(3., -2.);
        close(
            query.world_to_armature(root, world(center)).unwrap(),
            center,
        );
        close(
            query.armature_to_world(root, center).unwrap(),
            world(center),
        );
        close(
            query
                .bone_world_transform(root, "root")
                .unwrap()
                .translation
                .truncate(),
            world(Vec2::ZERO),
        );
        let slot = query.slot_entity(root, "slot").unwrap();
        close(
            query
                .slot_world_transform(root, "slot")
                .unwrap()
                .translation
                .truncate(),
            world(center),
        );
        assert_eq!(query.hit_point(root, world(center)).unwrap(), Some(slot));
        assert!(
            !query
                .contains_point(root, world(center + Vec2::X * 6.))
                .unwrap()
        );
        let start = world(center - Vec2::X * 10.);
        let end = world(center + Vec2::X * 10.);
        let hit = query.intersects_segment(root, start, end).unwrap().unwrap();
        assert_eq!(hit.slot_entity, slot);
        close(hit.point, world(center - Vec2::X * 5.));
        assert!((hit.fraction - 0.25).abs() < 0.001);
        close(hit.normal.unwrap(), (start - end).normalize());
        let inside = query
            .intersects_segment(root, world(center), world(center + Vec2::Y))
            .unwrap()
            .unwrap();
        assert_eq!(inside.fraction, 0.);
        assert!(inside.normal.is_none());
        assert!(
            query
                .intersects_segment(root, start, start)
                .unwrap()
                .is_none()
        );
        assert!(
            query
                .intersects_segment(root, start, world(center))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            query.slot_entity(root, "unknown"),
            Err(DragonBonesQueryError::SlotNotFound)
        );
        assert_eq!(
            query.bone_world_transform(root, "unknown"),
            Err(DragonBonesQueryError::BoneNotFound)
        );
    }
}

#[test]
fn overlap_prefers_the_frontmost_slot_then_the_nearest_boundary() {
    let mut rig = rig_with_bounds("rectangle");
    let arm = &mut rig["armature"][0];
    arm["slot"] = json!([
        {"name":"top","parent":"root","zIndex":2},
        {"name":"bottom","parent":"root","zIndex":1}
    ]);
    let zone = |name: &str, x: f64| {
        json!({"name":name,"display":[{
            "name":"box","type":"boundingBox","subType":"rectangle","width":10,"height":8,"transform":{"x":x}
        }]})
    };
    arm["skin"][0]["slot"] = json!([zone("top", 2.), zone("bottom", 0.)]);
    let (mut app, root) = setup(&rig, Transform::default());
    let mut state = SystemState::<DragonBonesQuery>::new(app.world_mut());
    let query = state.get(app.world()).unwrap();
    let top = query.slot_entity(root, "top").unwrap();
    let bottom = query.slot_entity(root, "bottom").unwrap();
    assert_eq!(
        app.world()
            .get::<DragonBonesSlot>(top)
            .unwrap()
            .slot
            .index(),
        0
    );
    assert_eq!(
        app.world().get::<DragonBonesInstance>(root).unwrap().slots[0],
        bottom
    );
    assert_eq!(query.hit_point(root, Vec2::ZERO).unwrap(), Some(top));
    assert_eq!(query.hit_point(root, Vec2::new(7., 0.)).unwrap(), Some(top));
    let hit = query
        .intersects_segment(root, Vec2::new(-10., 0.), Vec2::new(10., 0.))
        .unwrap()
        .unwrap();
    assert_eq!(hit.slot_entity, bottom);
    close(hit.point, Vec2::new(-5., 0.));
    app.world_mut()
        .write_message(DragonBonesCommand::set_slot_visible(root, "top", false));
    app.update();
    assert_eq!(
        state
            .get(app.world())
            .unwrap()
            .hit_point(root, Vec2::ZERO)
            .unwrap(),
        Some(bottom)
    );
    *app.world_mut().get_mut::<Visibility>(root).unwrap() = Visibility::Hidden;
    app.update();
    assert!(
        !state
            .get(app.world())
            .unwrap()
            .contains_point(root, Vec2::ZERO)
            .unwrap()
    );
}

#[test]
fn distinguish_missing_singular_and_unbounded_roots() {
    let (mut app, root) = setup(&child_rig::chain(2), Transform::default());
    let mut state = SystemState::<DragonBonesQuery>::new(app.world_mut());
    assert!(
        !state
            .get(app.world())
            .unwrap()
            .contains_point(root, Vec2::ZERO)
            .unwrap()
    );
    app.world_mut().get_mut::<Transform>(root).unwrap().scale.x = 0.;
    app.update();
    assert_eq!(
        state
            .get(app.world())
            .unwrap()
            .world_to_armature(root, Vec2::ZERO),
        Err(DragonBonesQueryError::NonInvertible)
    );
    app.world_mut().entity_mut(root).despawn();
    app.update();
    assert_eq!(
        state.get(app.world()).unwrap().hit_point(root, Vec2::ZERO),
        Err(DragonBonesQueryError::MissingInstance)
    );
}

#[test]
fn nested_bone_and_attachment_follow_the_same_world_transform_in_one_frame() {
    let mut rig = child_rig::chain(2);
    rig["armature"][0]["skin"][0]["slot"][0]["display"][0]["transform"] =
        json!({"x":8,"y":-3,"skX":23,"skY":12});
    let (mut app, root) = setup(&rig, Transform::from_scale(Vec3::new(1.5, -2., 1.)));
    let child = app
        .world_mut()
        .query_filtered::<Entity, With<DragonBonesChildArmature>>()
        .single(app.world())
        .unwrap();
    let mount = app
        .world_mut()
        .spawn(DragonBonesBoneAttachment {
            root: child,
            bone: "root".into(),
            offset: Transform::IDENTITY,
        })
        .id();

    #[derive(Resource, Default)]
    struct Observation(bool);
    app.init_resource::<Observation>();
    app.add_systems(
        PostUpdate,
        (move |db: DragonBonesQuery,
               attachments: Query<(&GlobalTransform, &DragonBonesAttachmentStatus)>,
               mut seen: ResMut<Observation>| {
            let (global, status) = attachments.get(mount).unwrap();
            if *status != DragonBonesAttachmentStatus::Attached {
                return;
            }
            let bone = db.bone_world_transform(child, "root").unwrap();
            close(global.translation().truncate(), bone.translation.truncate());
            let hand = Vec2::new(7., 9.);
            close(
                db.world_to_armature(child, db.armature_to_world(child, hand).unwrap())
                    .unwrap(),
                hand,
            );
            seen.0 = true;
        })
        .after(DragonBonesSystems::SyncAttachments),
    );
    app.world_mut()
        .get_mut::<Transform>(root)
        .unwrap()
        .translation
        .x += 40.;
    app.update();
    assert!(app.world().resource::<Observation>().0);
    assert!(
        (app.world()
            .get::<GlobalTransform>(mount)
            .unwrap()
            .translation()
            .x
            - 52.)
            .abs()
            < 0.001
    );
    app.world_mut()
        .get_mut::<DragonBonesBoneAttachment>(mount)
        .unwrap()
        .bone = "missing".into();
    app.update();
    assert_eq!(
        *app.world()
            .get::<DragonBonesAttachmentStatus>(mount)
            .unwrap(),
        DragonBonesAttachmentStatus::MissingBone
    );
    app.world_mut().entity_mut(root).despawn();
    app.update();
    assert_eq!(
        *app.world()
            .get::<DragonBonesAttachmentStatus>(mount)
            .unwrap(),
        DragonBonesAttachmentStatus::MissingRoot
    );
}

#[test]
fn logical_anchor_tracks_a_skinned_display_switch_without_a_frame_of_lag() {
    let mut rig = child_rig::chain(2);
    rig["armature"].as_array_mut().unwrap().remove(0);
    let arm = &mut rig["armature"][0];
    arm["bone"][0]["transform"] = json!({"x":9.0,"y":4.0});
    arm["skin"][0]["slot"][0]["display"] = json!([
        {"type":"image","name":"tex","transform":{"x":2}},
        {"type":"mesh","name":"armour","path":"tex","transform":{"x":7},
         "vertices":[0,0,8,0,0,8],"uvs":[0,0,1,0,0,1],"triangles":[0,1,2],
         "weights":[1,0,1,1,0,1,1,0,1],"slotPose":[1,0,0,1,0,0],"bonePose":[0,1,0,0,1,0,0]}
    ]);
    arm["animation"] = json!([{"name":"idle","duration":24,"playTimes":0,"slot":[{
        "name":"slot","displayFrame":[{"duration":12,"value":0},{"duration":12,"value":1}]
    }]}]);
    let (mut app, root) = setup(&rig, Transform::from_xyz(1., 2., 0.));
    let mut state = SystemState::<DragonBonesQuery>::new(app.world_mut());
    let slot = state
        .get(app.world())
        .unwrap()
        .slot_entity(root, "slot")
        .unwrap();
    app.world_mut()
        .write_message(DragonBonesCommand::pause(root));
    for (time, anchor, render) in [(0.25, 12., 12.), (0.75, 17., 1.), (0.25, 12., 12.)] {
        app.world_mut()
            .write_message(DragonBonesCommand::seek(root, time));
        app.update();
        let db = state.get(app.world()).unwrap();
        assert_eq!(db.slot_entity(root, "slot").unwrap(), slot);
        assert_eq!(
            db.slot_world_transform(root, "slot").unwrap().translation.x,
            anchor
        );
        assert_eq!(
            db.slot_render_transform(root, "slot")
                .unwrap()
                .translation
                .x,
            render
        );
    }
}

#[test]
fn polygon_edges_and_first_contact_are_independent_of_origin_and_winding() {
    // This rectangle is entirely outside [0,width] × [0,height] in slot
    // space. Exercise vertical and horizontal rays in both winding orders.
    for vertices in [
        json!([30, 40, 40, 40, 40, 48, 30, 48]),
        json!([30, 48, 40, 48, 40, 40, 30, 40, 30, 48]),
    ] {
        let mut rig = rig_with_bounds("polygon");
        rig["armature"][0]["skin"][0]["slot"][0]["display"][0]["vertices"] = vertices;
        let (mut app, root) = setup(&rig, Transform::IDENTITY);
        let mut state = SystemState::<DragonBonesQuery>::new(app.world_mut());
        let db = state.get(app.world()).unwrap();
        let center = Vec2::new(38., 42.);
        for offset in [
            Vec2::ZERO,
            Vec2::new(-5., -4.),
            Vec2::new(5., 4.),
            Vec2::Y * -4.,
        ] {
            assert!(db.contains_point(root, center + offset).unwrap());
            let hit = db
                .intersects_segment(root, center + offset, center)
                .unwrap()
                .unwrap();
            assert_eq!((hit.fraction, hit.normal), (0., None));
        }
        for (axis, distance) in [(Vec2::X, 5.), (-Vec2::X, 5.), (Vec2::Y, 4.), (-Vec2::Y, 4.)] {
            let hit = db
                .intersects_segment(root, center + axis * 10., center - axis * 10.)
                .unwrap()
                .unwrap();
            close(hit.point, center + axis * distance);
            close(hit.normal.unwrap(), axis);
        }
        let edge = center - Vec2::Y * 4.;
        let hit = db
            .intersects_segment(root, edge - Vec2::X * 9., edge)
            .unwrap()
            .unwrap();
        close(hit.point, edge - Vec2::X * 5.);
    }
}

#[test]
fn malformed_polygons_report_an_error_without_panicking_in_the_loader() {
    for vertices in [
        json!([]),
        json!([0, 0, 1, 1, 2, 2]),
        json!([0, 0, 4, 0, 4, 4, 0]),
    ] {
        let mut rig = rig_with_bounds("polygon");
        rig["armature"][0]["skin"][0]["slot"][0]["display"][0]["vertices"] = vertices;
        let (mut app, root) = setup(&rig, Transform::IDENTITY);
        let mut state = SystemState::<DragonBonesQuery>::new(app.world_mut());
        let db = state.get(app.world()).unwrap();
        assert_eq!(
            db.contains_point(root, Vec2::ZERO),
            Err(DragonBonesQueryError::InvalidBounds)
        );
    }
}
