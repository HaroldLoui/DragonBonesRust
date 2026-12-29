//! Optional pixel-level check for the real 2D render pipeline. Run on a GPU
//! with `cargo test -p dragonbones-bevy --test render_gpu -- --ignored`.
#[path = "common/child_rig.rs"]
mod child_rig;
#[path = "common/offscreen.rs"]
mod offscreen;

use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use dragonbones_bevy::{DragonBonesRuntime, prelude::*};
use offscreen::capture;
use serde_json::json;

fn assert_pixel(image: &Image, x: u32, expected: [u8; 3]) {
    let color = image.get_color_at(x, 32).unwrap().to_srgba();
    let rgb = [color.red, color.green, color.blue].map(|v| (v * 255.0).round() as u8);
    assert!(
        rgb.iter()
            .zip(expected)
            .all(|(v, want)| v.abs_diff(want) <= 5),
        "pixel x={x}, got {rgb:?}, expected {expected:?}"
    );
}

#[test]
#[ignore = "requires a graphics device for offscreen rendering"]
fn sorting_visibility_culling_and_mesh_switch_reach_the_render_target() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                synchronous_pipeline_compilation: true,
                ..default()
            })
            .disable::<WinitPlugin>(),
    )
    .add_plugins(DragonBonesPlugin)
    .insert_resource(ClearColor(Color::BLACK));
    app.finish();
    app.cleanup();
    let (target, white) = {
        let mut images = app.world_mut().resource_mut::<Assets<Image>>();
        let target = images.add(Image::new_target_texture(
            128,
            64,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let white = images.add(Image::new_fill(
            Extent3d {
                width: 32,
                height: 32,
                ..default()
            },
            TextureDimension::D2,
            &[255; 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        ));
        (target, white)
    };
    app.world_mut()
        .spawn((Camera2d, RenderTarget::Image(target.clone().into())));
    let mut rig = child_rig::chain(2);
    rig["armature"][1]["skin"][0]["slot"][0]["display"] = json!([
        {"type":"image","name":"tex","transform":{"x":-20}},
        {"type":"mesh","name":"tex","vertices":[12,-8,28,-8,28,8,12,8],
         "uvs":[0,0,1,0,1,1,0,1],"triangles":[0,1,2,0,2,3],
         "weights":[1,0,1, 1,0,1, 1,0,1, 1,0,1],
         "slotPose":[1,0,0,1,0,0], "bonePose":[0,1,0,0,1,0,0]}
    ]);
    let request = child_rig::install(&mut app, &rig);
    app.world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .get_mut(&request.atlas)
        .unwrap()
        .texture = white;
    // Bevy installs its own meshes on startup. Snapshot them before spawning.
    app.update();
    let private = render_case(&mut app, &target, &request, false);
    let shared = render_case(&mut app, &target, &request, true);
    assert_eq!(private.len(), shared.len());
    for (index, (a, b)) in private.iter().zip(&shared).enumerate() {
        assert!(a == b, "different pixels in capture {index}");
    }
}

fn render_case(
    app: &mut App,
    target: &Handle<Image>,
    request: &DragonBonesArmature,
    share: bool,
) -> Vec<Vec<u8>> {
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    app.world_mut()
        .resource_mut::<DragonBonesSorting>()
        .armature_z_step = 0.0;
    let mesh_ids = |app: &App| {
        app.world()
            .resource::<Assets<Mesh>>()
            .ids()
            .collect::<std::collections::HashSet<_>>()
    };
    let baseline = mesh_ids(app);
    let mut roots = [(); 2].map(|_| app.world_mut().spawn(request.clone()).id());
    app.update();
    roots.sort_by_key(|&entity| {
        app.world()
            .get::<DragonBonesInstance>(entity)
            .unwrap()
            .armature
            .index()
    });
    app.world_mut()
        .get_mut::<Transform>(roots[0])
        .unwrap()
        .translation
        .z = 1.0;
    app.world_mut().resource_mut::<Time<Virtual>>().pause();
    let children = roots.map(|root| {
        let parent = app
            .world()
            .get::<DragonBonesInstance>(root)
            .unwrap()
            .armature;
        app.world_mut()
            .query::<(&DragonBonesChildArmature, &DragonBonesInstance)>()
            .iter(app.world())
            .find(|(link, _)| link.parent == parent)
            .unwrap()
            .1
            .armature
    });
    let slots = children.map(|id| {
        app.world_mut()
            .query::<(Entity, &DragonBonesSlot)>()
            .iter(app.world())
            .find(|(_, slot)| slot.armature == id)
            .unwrap()
            .0
    });
    let handles = slots.map(|entity| app.world().get::<Mesh2d>(entity).unwrap().0.id());
    assert_eq!(handles[0] == handles[1], share);
    for (i, child) in children.iter().enumerate() {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap();
        // This test controls the display and tint directly, including on
        // the zero-delta tick used to change the mesh.
        let arm = runtime.factory.armature_mut(*child);
        arm.animation.reset();
        let color = &mut arm.slots[0].color_transform;
        color.red_multiplier = if i == 0 { 1.0 } else { 0.0 };
        color.green_multiplier = 1.0 - color.red_multiplier;
        color.blue_multiplier = 0.0;
    }
    for _ in 0..12 {
        app.update();
    }
    let red = [255, 0, 0];
    let green = [0, 255, 0];
    let black = [0, 0, 0];
    let red_slot = slots[0];
    let mut pixels = Vec::new();
    let mut read = |app: &mut App| {
        let frame = capture(app, target);
        pixels.push(frame.data.clone().unwrap());
        frame
    };
    assert_pixel(&read(app), 44, red);
    assert!(app.world().get::<ViewVisibility>(red_slot).unwrap().get());
    app.world_mut()
        .resource_mut::<DragonBonesSorting>()
        .armature_z_step = 2.0;
    assert_pixel(&read(app), 44, green);
    *app.world_mut().get_mut::<Visibility>(roots[1]).unwrap() = Visibility::Hidden;
    assert_pixel(&read(app), 44, red);
    app.world_mut()
        .get_mut::<Transform>(roots[0])
        .unwrap()
        .translation
        .x = 500.0;
    assert_pixel(&read(app), 44, black);
    assert!(!app.world().get::<ViewVisibility>(red_slot).unwrap().get());
    *app.world_mut().get_mut::<Visibility>(roots[1]).unwrap() = Visibility::Inherited;
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap();
        runtime.factory.armature_mut(children[1]).slots[0].set_display_index(1, false);
        runtime.factory.advance_one(children[1], 0.0);
    }
    let frame = read(app);
    assert_pixel(&frame, 44, black);
    assert_pixel(&frame, 84, green);
    let stable = read(app);
    assert!(frame.data == stable.data, "unstable display switch");
    let missing = app.world().get::<Mesh2d>(slots[1]).unwrap().0.id();
    app.world_mut()
        .resource_mut::<Assets<Mesh>>()
        .remove(missing);
    let repaired = read(app);
    assert!(frame.data == repaired.data, "recovery changed pixels");
    // Move the influencing bone without changing the slot display or root.
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap();
        let bone = &mut runtime.factory.armature_mut(children[1]).bones[0];
        bone.offset.x = 24.0;
        bone.invalid_update();
        runtime.factory.advance_one(children[1], 0.0);
    }
    let frame = read(app);
    assert_pixel(&frame, 84, black);
    assert_pixel(&frame, 108, green);
    // Apply an additive red color offset (green + red => yellow) while keeping
    // the single shared material asset.
    {
        let mut runtime = app
            .world_mut()
            .get_non_send_mut::<DragonBonesRuntime>()
            .unwrap();
        let slot = &mut runtime.factory.armature_mut(children[1]).slots[0];
        slot.color_transform.red_offset = 1.0;
    }
    let yellow = [255, 255, 0];
    let frame = read(app);
    assert_pixel(&frame, 108, yellow);
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        1
    );
    for root in roots {
        app.world_mut().entity_mut(root).despawn();
    }
    app.update();
    let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
    assert_eq!(runtime.bound_armature_count(), 0);
    assert!(runtime.factory.armatures.iter().all(Option::is_none));
    assert!(
        app.world()
            .resource::<Assets<DragonBonesMaterial>>()
            .is_empty()
    );
    assert_eq!(mesh_ids(app), baseline);
    pixels
}
