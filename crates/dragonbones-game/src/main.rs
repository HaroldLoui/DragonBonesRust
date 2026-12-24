//! Signal Yard. A small game exercising only the Bevy-facing API.
//! Run with `cargo run --release -p dragonbones-game`.

use bevy::camera::ScalingMode;
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

mod level;
use level::*;

fn main() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "Signal Yard".into(),
                    resolution: (1280, 720).into(),
                    ..default()
                }),
                ..default()
            })
            .set(assets()),
    )
    .add_plugins((DragonBonesPlugin, DragonBonesDebugPlugin, Yard))
    .insert_resource(DragonBonesDebugConfig {
        enabled: false,
        ..default()
    })
    .add_systems(Startup, |mut commands: Commands| {
        commands.spawn(camera());
    })
    .add_systems(PreUpdate, input.after(bevy::input::InputSystems))
    .run();
}

fn assets() -> AssetPlugin {
    AssetPlugin {
        file_path: format!("{}/assets", env!("CARGO_MANIFEST_DIR")),
        ..default()
    }
}

fn camera() -> impl Bundle {
    (
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::AutoMin {
                min_width: 960.,
                min_height: 540.,
            },
            ..OrthographicProjection::default_2d()
        }),
    )
}

#[derive(Resource, Default)]
struct Controls {
    horizontal: f32,
    jump: bool,
    shoot: bool,
    skin: bool,
    pointer: Option<Vec2>,
    restart: bool,
}

fn input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    mut debug: ResMut<DragonBonesDebugConfig>,
    mut controls: ResMut<Controls>,
) {
    let left = keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]);
    let right = keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]);
    let mut pointer = None;
    if mouse.just_pressed(MouseButton::Left)
        && let Ok(window) = windows.single()
        && let Some(cursor) = window.cursor_position()
        && let Ok((camera, global)) = cameras.single()
    {
        pointer = camera.viewport_to_world_2d(global, cursor).ok();
    }
    if keys.just_pressed(KeyCode::F1) {
        debug.enabled = !debug.enabled;
    }
    *controls = Controls {
        horizontal: f32::from(right) - f32::from(left),
        jump: keys.any_just_pressed([KeyCode::Space, KeyCode::ArrowUp, KeyCode::KeyW]),
        shoot: keys.just_pressed(KeyCode::KeyJ),
        skin: keys.just_pressed(KeyCode::KeyC),
        pointer,
        restart: keys.just_pressed(KeyCode::KeyR),
    };
}

struct Yard;

impl Plugin for Yard {
    fn build(&self, app: &mut App) {
        app.init_resource::<Controls>()
            .init_resource::<Round>()
            .add_systems(Startup, (scenery, start))
            .add_systems(Update, restart.before(DragonBonesSystems::Cleanup))
            .add_systems(
                Update,
                (configure_playback, patrol, move_pilot)
                    .chain()
                    .after(DragonBonesSystems::Setup)
                    .before(DragonBonesSystems::Advance),
            )
            .add_systems(
                Update,
                (diagnostics, expire_beams).after(DragonBonesSystems::Advance),
            )
            .add_systems(
                PostUpdate,
                show_muzzle
                    .after(DragonBonesSystems::SyncAttachments)
                    .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(
                PostUpdate,
                (change_suit, fire, hud)
                    .chain()
                    .after(DragonBonesSystems::SyncAttachments),
            );
    }
}

#[derive(Component)]
struct InRound;
#[derive(Component)]
struct Relay;
#[derive(Component)]
struct Muzzle;
#[derive(Component)]
struct Rover(f32);
#[derive(Component)]
struct Beam(f32);
#[derive(Component)]
struct Hud;
#[derive(Component)]
struct Banner;

fn scenery(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((
        Sprite {
            image: assets.load("yard.png"),
            custom_size: Some(Vec2::new(960., 540.)),
            ..default()
        },
        Transform::from_xyz(0., 0., -10.),
    ));
    let label = |text: &str, at: Vec2, size: f32, color: Color| {
        (
            Text2d::new(text.to_owned()),
            TextFont::from_font_size(size),
            TextColor(color),
            Transform::from_translation(at.extend(20.)),
        )
    };
    let white = Color::srgb(1., 0.96, 0.85);
    let mint = Color::srgb(0.49, 1., 0.87);
    commands.spawn(label("SIGNAL YARD", Vec2::new(-370., 235.), 22., mint));
    commands.spawn(label(
        "Light all 3 relays",
        Vec2::new(-359., 210.),
        12.,
        white,
    ));
    commands.spawn((Hud, label("", Vec2::new(277., 233.), 15., white)));
    commands.spawn((Banner, label("", Vec2::new(0., 170.), 21., white)));
    commands.spawn(label("A/D  MOVE     SPACE  JUMP     J  FIRE     C / CLICK PILOT  SUIT     R  RESET     F1  DEBUG",
        Vec2::new(0.,-246.),13.,mint));
}

fn start(mut commands: Commands, assets: Res<AssetServer>) {
    spawn_round(&mut commands, &assets);
}

fn spawn_round(commands: &mut Commands, assets: &AssetServer) {
    let skeleton = assets.load("yard_ske.json");
    let atlas = assets.load("yard_tex.json");
    let character = |arm: &str, clip: &str, x: f32, y: f32, z: f32| {
        (
            InRound,
            DragonBonesArmature::new(skeleton.clone(), atlas.clone(), arm).with_animation(clip),
            Transform::from_xyz(x, y, z).with_scale(Vec3::new(0.5, -0.5, 1.)),
        )
    };
    let pilot = commands
        .spawn((
            Pilot::default(),
            character("Pilot", "idle", -370., FLOOR, 4.),
        ))
        .id();
    commands.spawn((
        InRound,
        Muzzle,
        Visibility::Hidden,
        DragonBonesBoneAttachment {
            root: pilot,
            bone: "muzzle".into(),
            offset: Transform::from_xyz(0., 0., 1.),
        },
        Sprite::from_color(Color::srgb(0.54, 1., 0.93), Vec2::new(9., 9.)),
    ));
    for (x, y) in [(364., FLOOR), (-381., MIDDLE), (390., HIGH)] {
        commands.spawn((Relay, character("Relay", "hover", x, y + 31., 2.)));
    }
    commands.spawn((
        Rover(145.),
        character("Rover", "roll", -90., FLOOR + 19., 3.),
    ));
}

fn show_muzzle(mut muzzle: Query<(&DragonBonesAttachmentStatus, &mut Visibility), With<Muzzle>>) {
    for (attachment, mut visible) in &mut muzzle {
        visible.set_if_neq(if *attachment == DragonBonesAttachmentStatus::Attached {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

fn restart(
    mut commands: Commands,
    assets: Res<AssetServer>,
    controls: Res<Controls>,
    old: Query<Entity, With<InRound>>,
    mut round: ResMut<Round>,
) {
    if !controls.restart {
        return;
    }
    for entity in &old {
        commands.entity(entity).despawn();
    }
    *round = Round::default();
    spawn_round(&mut commands, &assets);
}

fn configure_playback(
    mut ready: MessageReader<DragonBonesReadyEvent>,
    mut commands: MessageWriter<DragonBonesCommand>,
) {
    for event in ready.read() {
        commands.write(DragonBonesCommand::set_cache_frame_rate(event.entity, 24.));
    }
}

fn diagnostics(
    mut failures: MessageReader<DragonBonesLoadFailedEvent>,
    mut errors: MessageReader<DragonBonesCommandError>,
    actors: Query<Option<&DragonBonesTextureStatus>, (With<InRound>, With<DragonBonesArmature>)>,
    mut round: ResMut<Round>,
) {
    // The robot and patrol should start together regardless of the time it
    // takes to load the PNG. Cleared relays leave the query during play.
    if !round.started
        && !actors.is_empty()
        && actors
            .iter()
            .all(|s| s.is_some_and(DragonBonesTextureStatus::is_ready))
    {
        round.started = true;
    }
    for failure in failures.read() {
        error!(
            "{:?} on {:?}: {}",
            failure.kind, failure.entity, failure.message
        );
        round.error = Some(format!("Asset error / {:?}", failure.kind));
    }
    for failure in errors.read() {
        error!(
            "{:?} on {:?}: {}",
            failure.kind, failure.armature, failure.message
        );
        round.error = Some(format!("Command error / {:?}", failure.kind));
    }
}

fn hud(
    round: Res<Round>,
    pilot: Query<&DragonBonesAnimationStatus, With<Pilot>>,
    mut hud: Query<&mut Text2d, With<Hud>>,
    mut banner: Query<&mut Text2d, (With<Banner>, Without<Hud>)>,
) {
    let current = pilot.single().ok().and_then(|s| s.current());
    if let Ok(mut text) = hud.single_mut() {
        let (action, progress) =
            current.map_or(("loading", 0.), |s| (s.animation.as_str(), s.progress()));
        let label = format!(
            "HP {}/3    RELAYS {}/3    {action} {:>3.0}%",
            round.hp,
            round.hits,
            100. * progress
        );
        if text.0 != label {
            text.0 = label;
        }
    }
    if let Ok(mut text) = banner.single_mut() {
        let title = if let Some(message) = &round.error {
            message.as_str()
        } else if !round.started {
            "LOADING YARD"
        } else if round.hp == 0 {
            "OUT OF POWER   /   R TO RETRY"
        } else if round.hits == 3 {
            "ALL RELAYS ONLINE   /   R TO REPLAY"
        } else {
            ""
        };
        if text.0 != title {
            text.0 = title.into();
        }
    }
}

#[cfg(test)]
mod tests;
