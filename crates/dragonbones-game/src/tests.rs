use super::*;
use bevy::asset::AssetApp;
use bevy::image::{CompressedImageFormats, ImageLoader};
use bevy::time::TimeUpdateStrategy;
use std::time::{Duration, Instant};

fn tick(app: &mut App, controls: Controls) {
    *app.world_mut().resource_mut::<Controls>() = controls;
    app.update();
    let round = app.world().resource::<Round>();
    assert!(round.error.is_none(), "{:?}", round.error);
}

fn walk(app: &mut App, horizontal: f32, frames: usize) {
    for _ in 0..frames {
        tick(
            app,
            Controls {
                horizontal,
                ..default()
            },
        );
    }
}

fn wait_for_textures(app: &mut App) {
    let start = Instant::now();
    loop {
        tick(app, Controls::default());
        let mut q = app.world_mut().query::<&DragonBonesTextureStatus>();
        if q.iter(app.world()).filter(|s| s.is_ready()).count() == 5 {
            break;
        }
        assert!(start.elapsed().as_secs() < 10, "assets did not load");
        std::thread::yield_now();
    }
}

fn headless(share: bool, skip: bool) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        assets(),
        TransformPlugin,
        bevy::input::InputPlugin,
    ))
    .init_asset::<Image>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .add_plugins((DragonBonesPlugin, Yard))
    .insert_resource(DragonBonesSyncConfig {
        skip_clean_armatures: skip,
    })
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1. / 60.,
    )));
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    wait_for_textures(&mut app);
    app
}

fn player(app: &mut App) -> Entity {
    app.world_mut()
        .query_filtered::<Entity, With<Pilot>>()
        .single(app.world())
        .unwrap()
}

fn expect_clip(app: &App, root: Entity, clip: &str) {
    assert_eq!(
        app.world()
            .get::<DragonBonesAnimationStatus>(root)
            .unwrap()
            .animation_name(),
        Some(clip)
    );
}

#[test]
fn keyboard_edges_apply_in_the_same_frame_and_holding_reset_does_not_repeat() {
    use bevy::input::{
        ButtonState, InputSystems,
        keyboard::{Key, KeyboardInput},
    };
    let mut app = headless(false, true);
    app.init_resource::<DragonBonesDebugConfig>()
        .add_systems(PreUpdate, input.after(InputSystems));
    let root = player(&mut app);
    let press = |app: &mut App, code, key| {
        app.world_mut().write_message(KeyboardInput {
            key_code: code,
            logical_key: key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    };
    press(&mut app, KeyCode::KeyD, Key::Character("d".into()));
    press(&mut app, KeyCode::KeyJ, Key::Character("j".into()));
    app.update();
    let status = app.world().get::<DragonBonesAnimationStatus>(root).unwrap();
    assert!(status.is_playing("fire") && status.is_playing("walk"));
    assert!(app.world().get::<Transform>(root).unwrap().translation.x > -370.);
    app.update();
    assert!(!app.world().resource::<Controls>().shoot);
    press(&mut app, KeyCode::KeyR, Key::Character("r".into()));
    app.update();
    let next = player(&mut app);
    assert_ne!(root, next);
    app.update();
    assert_eq!(player(&mut app), next);
}

#[test]
fn play_through_all_three_relays_and_restart() {
    for share in [false, true] {
        for skip in [false, true] {
            let mut app = headless(share, skip);
            let root = player(&mut app);
            let initial = app.world().resource::<Assets<Mesh>>().len();
            let pos = |app: &App| app.world().get::<Transform>(root).unwrap().translation;
            expect_clip(&app, root, "idle");
            let mut db = bevy::ecs::system::SystemState::<DragonBonesQuery>::new(app.world_mut());
            let head = db
                .get(app.world())
                .unwrap()
                .slot_entity(root, "head")
                .unwrap();
            let uv = |app: &App| {
                let id = &app.world().get::<Mesh2d>(head).unwrap().0;
                app.world()
                    .resource::<Assets<Mesh>>()
                    .get(id)
                    .unwrap()
                    .attribute(Mesh::ATTRIBUTE_UV_0)
                    .unwrap()
                    .clone()
            };
            let before = uv(&app);
            tick(
                &mut app,
                Controls {
                    pointer: Some(Vec2::new(-370., FLOOR + 35.)),
                    ..default()
                },
            );
            walk(&mut app, 0., 1);
            assert_ne!(before, uv(&app));
            tick(
                &mut app,
                Controls {
                    skin: true,
                    ..default()
                },
            );
            walk(&mut app, 0., 1);
            assert_eq!(before, uv(&app));

            tick(
                &mut app,
                Controls {
                    horizontal: 1.,
                    shoot: true,
                    ..default()
                },
            );
            let status = app.world().get::<DragonBonesAnimationStatus>(root).unwrap();
            assert!(status.is_playing("fire") && status.is_playing("walk"));
            assert_eq!(app.world().resource::<Round>().hits, 0);
            walk(&mut app, 1., 8);
            assert_eq!(app.world().resource::<Round>().hits, 1);
            walk(&mut app, 0., 24);
            tick(
                &mut app,
                Controls {
                    horizontal: 1.,
                    jump: true,
                    ..default()
                },
            );
            expect_clip(&app, root, "jump");
            walk(&mut app, 1., 31);
            expect_clip(&app, root, "fall");
            walk(&mut app, 1., 14);
            assert_eq!(pos(&app).y, MIDDLE);
            expect_clip(&app, root, "walk");

            tick(
                &mut app,
                Controls {
                    horizontal: -1.,
                    shoot: true,
                    ..default()
                },
            );
            walk(&mut app, 0., 28);
            assert_eq!(app.world().resource::<Round>().hits, 2);
            walk(&mut app, 1., 23);
            tick(
                &mut app,
                Controls {
                    horizontal: 1.,
                    jump: true,
                    ..default()
                },
            );
            walk(&mut app, 1., 46);
            assert_eq!(pos(&app).y, HIGH);
            tick(
                &mut app,
                Controls {
                    shoot: true,
                    ..default()
                },
            );
            walk(&mut app, 0., 16);
            assert_eq!(app.world().resource::<Round>().hits, 3);
            assert_eq!(
                app.world_mut()
                    .query_filtered::<Entity, With<Relay>>()
                    .iter(app.world())
                    .count(),
                0
            );
            tick(
                &mut app,
                Controls {
                    restart: true,
                    ..default()
                },
            );
            assert!(app.world().get_entity(root).is_err());
            wait_for_textures(&mut app);
            assert_eq!(app.world().resource::<Round>().hits, 0);
            assert_eq!(app.world().resource::<Assets<Mesh>>().len(), initial);
        }
    }
}

#[test]
fn damage_interrupts_the_shot_and_death_stops_movement() {
    let mut app = headless(false, true);
    let root = player(&mut app);
    let rover = app
        .world_mut()
        .query_filtered::<Entity, With<Rover>>()
        .single(app.world())
        .unwrap();
    for hp in (0..3).rev() {
        let x = app.world().get::<Transform>(rover).unwrap().translation.x;
        app.world_mut()
            .get_mut::<Transform>(root)
            .unwrap()
            .translation
            .x = x;
        tick(
            &mut app,
            Controls {
                shoot: true,
                ..default()
            },
        );
        assert_eq!(app.world().resource::<Round>().hp, hp);
        expect_clip(&app, root, if hp == 0 { "down" } else { "hurt" });
        app.world_mut()
            .get_mut::<Transform>(root)
            .unwrap()
            .translation
            .x = -370.;
        walk(&mut app, 0., 96);
    }
    walk(&mut app, 1., 10);
    assert_eq!(
        app.world().get::<Transform>(root).unwrap().translation.x,
        -370.
    );
    assert_eq!(app.world().resource::<Round>().hits, 0);
}

#[test]
#[ignore = "requires a Vulkan or other graphics adapter"]
fn render_yard_with_attachments_and_debug_overlay() {
    use bevy::camera::RenderTarget;
    use bevy::render::{RenderPlugin, render_resource::TextureFormat};
    use bevy::window::ExitCondition;
    use bevy::winit::WinitPlugin;
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(assets())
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
    .add_plugins((DragonBonesPlugin, DragonBonesDebugPlugin, Yard))
    .insert_resource(DragonBonesDebugConfig {
        enabled: false,
        ..default()
    })
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1. / 60.,
    )));
    app.finish();
    app.cleanup();
    let target = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            1280,
            720,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    app.world_mut()
        .spawn((camera(), RenderTarget::Image(target.clone().into())));
    wait_for_textures(&mut app);
    walk(&mut app, 0., 14);
    let idle = offscreen::capture(&mut app, &target);
    let mut samples = 0;
    for x in 112..180 {
        for y in 470..583 {
            let c = idle.get_color_at(x, y).unwrap().to_srgba();
            if c.green > 0.8 && c.blue > 0.7 {
                samples += 1;
            }
        }
    }
    assert!(samples > 20, "pilot did not render");
    tick(
        &mut app,
        Controls {
            shoot: true,
            ..default()
        },
    );
    walk(&mut app, 0., 6);
    let shot = offscreen::capture(&mut app, &target);
    assert_eq!(app.world().resource::<Round>().hits, 1);
    app.world_mut()
        .resource_mut::<DragonBonesDebugConfig>()
        .enabled = true;
    let debug = offscreen::capture(&mut app, &target);
    assert!(debug.data != shot.data);
    if let Some(dir) = std::env::var_os("DB_SCREENSHOTS") {
        for (name, image) in [("idle", idle), ("shot", shot), ("debug", debug)] {
            image
                .try_into_dynamic()
                .unwrap()
                .save(std::path::Path::new(&dir).join(format!("{name}.png")))
                .unwrap();
        }
    }
}

#[path = "../../dragonbones-bevy/tests/common/offscreen.rs"]
mod offscreen;
