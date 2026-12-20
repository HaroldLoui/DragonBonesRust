//! Offscreen throughput with real PNGs. Example invocation:
//! cargo run --release -p dragonbones-bevy --example mesh_sharing -- Dragon --share --bands
//! Use Dragon, Shoot or Rooster. Omit --bands for equal root depths.
//! Set DUMP to save the final RGBA bytes for comparison across runs.
#[path = "../tests/common/offscreen.rs"]
mod offscreen;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::core_pipeline::core_2d::Transparent2d;
use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::{
    Render, RenderApp, RenderPlugin, RenderSystems, render_phase::ViewSortedRenderPhases,
};
use bevy::time::TimeUpdateStrategy;
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;
use dragonbones_bevy::{DragonBonesRuntime, prelude::*};
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use offscreen::{capture, fence};

fn main() {
    let choice = std::env::args().nth(1).unwrap_or("Dragon".to_owned());
    let frames = 180;
    let (dir, action, count) = match choice.as_str() {
        "Dragon" => ("Dragon", "walk", 100),
        "Rooster" => ("Rooster_Ani", "rooster_eat_anim", 50),
        "Shoot" => ("PlantAnimate", "Shoot", 80),
        _ => panic!("unknown fixture"),
    };

    let separate = std::env::args().any(|arg| arg == "--bands");
    let share = std::env::args().any(|arg| arg == "--share");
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
    app.sub_app_mut(RenderApp).add_systems(
        Render,
        read_phase
            .after(RenderSystems::Prepare)
            .before(RenderSystems::Render),
    );
    app.cleanup();
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;

    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1. / 60.,
    )));
    let target = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            1280,
            720,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    app.world_mut().spawn((
        Camera2d,
        Msaa::Off,
        RenderTarget::Image(target.clone().into()),
    ));
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets")
        .join(dir);
    let read = |s: &str| std::fs::read(root.join(format!("{dir}_{s}"))).unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&read("ske.json")).unwrap();
    let tex: serde_json::Value = serde_json::from_slice(&read("tex.json")).unwrap();
    let mut parser = ObjectDataParser::new();
    let data = parser.parse_dragon_bones_data(&raw, 1.).unwrap();
    let mut page = TextureAtlasData::default();
    assert!(parser.parse_texture_atlas_data(&tex, &mut page, 1.));
    let image = Image::from_buffer(
        &read("tex.png"),
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::default(),
        RenderAssetUsages::default(),
    )
    .unwrap();
    let texture = app.world_mut().resource_mut::<Assets<Image>>().add(image);
    let armature_name = data.armature_names[0].clone();
    let skeleton = app
        .world_mut()
        .resource_mut::<Assets<SkeletonAsset>>()
        .add(SkeletonAsset {
            data: Arc::new(data),
        });
    let atlas = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: page,
            texture,
        });
    let aabb = &raw["armature"][0]["aabb"];
    let w = aabb["width"].as_f64().unwrap() as f32;
    let h = aabb["height"].as_f64().unwrap() as f32;
    let stride = 720. / (count as f32 / 10.);
    let scale = (120. / w).min((stride - 4.) / h);
    let dx = (aabb["x"].as_f64().unwrap() as f32 + w / 2.) * scale;
    let dy = (aabb["y"].as_f64().unwrap() as f32 + h / 2.) * scale;
    for i in 0..count {
        let x = 128. * ((i % 10) as f32 + 0.5) - 640. - dx;
        let y = stride * ((i / 10) as f32 + 0.5) - 360. + dy;
        app.world_mut().spawn((
            DragonBonesArmature {
                skeleton: skeleton.clone(),
                atlas: atlas.clone(),
                armature_name: armature_name.clone(),
                animation: Some(action.into()),
            },
            Transform::from_xyz(x, y, if separate { i as f32 } else { 0.0 })
                .with_scale(Vec3::new(scale, -scale, 1.)),
        ));
    }
    for _ in 0..48 {
        app.update();
        fence(&app);
    }
    assert_eq!(
        app.world()
            .get_non_send::<DragonBonesRuntime>()
            .unwrap()
            .bound_armature_count(),
        count
    );
    let visible = app
        .world_mut()
        .query_filtered::<&ViewVisibility, With<DragonBonesSlot>>()
        .iter(app.world())
        .filter(|v| v.get())
        .count();
    assert!(visible > count);
    let owned = app
        .world_mut()
        .query_filtered::<&Mesh2d, With<DragonBonesSlot>>()
        .iter(app.world())
        .map(|m| m.0.id())
        .collect::<std::collections::HashSet<_>>();
    assert!(!owned.is_empty());
    let other = app.world().resource::<Assets<Mesh>>().len() - owned.len();

    // Measure whole updates with normal render pipelining. Wait only outside the sample.
    let mut frame_ns = Vec::with_capacity(frames);
    let start = Instant::now();
    for _ in 0..frames {
        let t = Instant::now();
        app.update();
        frame_ns.push(t.elapsed().as_nanos());
    }
    let avg = start.elapsed().as_nanos() as f64 / frames as f64;
    fence(&app);
    let batches = BATCHES.load(Ordering::Relaxed);
    let instances = INSTANCES.load(Ordering::Relaxed);
    assert!(instances > 0);
    let frame = capture(&mut app, &target);
    let bytes = frame.data.unwrap();
    let pixels = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|s| s[0] > 4 || s[1] > 4 || s[2] > 4)
        .count();
    assert!(pixels > 2000);
    let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, v| {
        (h ^ *v as u64).wrapping_mul(0x100000001b3)
    });
    if let Ok(p) = std::env::var("DUMP") {
        std::fs::write(p, &bytes).unwrap();
    }
    let entities = app
        .world_mut()
        .query_filtered::<Entity, With<DragonBonesArmature>>()
        .iter(app.world())
        .collect::<Vec<_>>();
    for entity in entities {
        app.world_mut().entity_mut(entity).despawn();
    }
    app.update();
    let meshes = app.world().resource::<Assets<Mesh>>();
    assert!(owned.iter().all(|id| meshes.get(*id).is_none()));
    assert_eq!(meshes.len(), other);
    frame_ns.sort_unstable();
    let m = (frame_ns[frames / 2] + frame_ns[frames / 2 - 1]) as f64 / 2.;
    let p95 = frame_ns[(frames * 95 / 100).min(frames - 1)];
    println!(
        "scene frames actors visible_slots lit_pixels hash avg_ns median_ns p95_ns batches instances meshes"
    );
    println!(
        "{choice} {frames} {count} {visible} {pixels} {hash:x} {avg} {m} {p95} {batches} {instances} {}",
        owned.len()
    );
}

static BATCHES: AtomicUsize = AtomicUsize::new(0);
static INSTANCES: AtomicUsize = AtomicUsize::new(0);
// Inspect one warm frame only. A batch leader's range covers its followers.
fn read_phase(phases: Res<ViewSortedRenderPhases<Transparent2d>>, mut tick: Local<usize>) {
    *tick += 1;
    if *tick != 35 {
        return;
    }
    let mut batches = 0;
    let mut instances = 0;
    for phase in phases.0.values() {
        let mut index = 0;
        while index < phase.items.len() {
            let item = phase.items.get_index(index).unwrap().1;
            let size = item.batch_range.len();
            if size > 0 {
                batches += 1;
                instances += size;
            }
            index += size.max(1);
        }
    }
    assert!(instances > 0);
    BATCHES.store(batches, Ordering::Relaxed);
    INSTANCES.store(instances, Ordering::Relaxed);
}
