//! Movement owns the base layer. Firing briefly owns the arm subtree, and
//! hurt/death interrupt both. These priorities are local to this example.
use super::*;

pub(super) const FLOOR: f32 = -166.;
pub(super) const MIDDLE: f32 = -58.;
pub(super) const HIGH: f32 = 50.;
const LEDGES: [(f32, f32, f32); 3] = [
    (45., 341., HIGH),
    (-315., 62., MIDDLE),
    (-480., 480., FLOOR),
];

#[derive(Resource)]
pub(super) struct Round {
    pub started: bool,
    pub hp: u8,
    pub hits: u8,
    pub error: Option<String>,
}

impl Default for Round {
    fn default() -> Self {
        Self {
            started: false,
            hp: 3,
            hits: 0,
            error: None,
        }
    }
}

impl Round {
    fn active(&self) -> bool {
        self.started && self.hp > 0 && self.hits < 3 && self.error.is_none()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Motion {
    #[default]
    Idle,
    Walk,
    Jump,
    Fall,
    Hurt,
    Down,
}

impl Motion {
    fn config(self) -> DragonBonesPlayConfig {
        let clip = match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::Jump => "jump",
            Self::Fall => "fall",
            Self::Hurt => "hurt",
            Self::Down => "down",
        };
        let interrupt = matches!(self, Self::Hurt | Self::Down);
        DragonBonesPlayConfig::new(clip)
            .with_play_times(if matches!(self, Self::Idle | Self::Walk) {
                0
            } else {
                1
            })
            .with_fade_out_mode(if interrupt {
                DragonBonesFadeOutMode::All
            } else {
                DragonBonesFadeOutMode::SameLayer
            })
    }
}

#[derive(Component, Default)]
pub(super) struct Pilot {
    motion: Motion,
    vy: f32,
    invulnerable: f32,
    cooldown: f32,
    amber: bool,
}

pub(super) fn patrol(
    time: Res<Time>,
    round: Res<Round>,
    mut rover: Query<(&mut Rover, &mut Transform)>,
) {
    if !round.active() {
        return;
    }
    for (mut rover, mut transform) in &mut rover {
        transform.translation.x += rover.0 * time.delta_secs().min(0.05);
        if transform.translation.x.abs() > 250. {
            transform.translation.x = transform.translation.x.clamp(-250., 250.);
            rover.0 = -rover.0;
            transform.scale.x = -transform.scale.x;
        }
    }
}

pub(super) fn move_pilot(
    time: Res<Time>,
    controls: Res<Controls>,
    mut round: ResMut<Round>,
    rover: Query<&Transform, With<Rover>>,
    mut player: Query<
        (
            Entity,
            &mut Transform,
            &mut Pilot,
            &DragonBonesAnimationStatus,
        ),
        Without<Rover>,
    >,
    mut commands: MessageWriter<DragonBonesCommand>,
) {
    if !round.active() {
        return;
    }
    let Ok((entity, mut transform, mut pilot, status)) = player.single_mut() else {
        return;
    };
    let dt = time.delta_secs().min(0.05);
    let mut pos = transform.translation;
    let grounded = LEDGES
        .iter()
        .any(|&(l, r, y)| pos.y == y && (l..=r).contains(&pos.x));
    if grounded && controls.jump && pilot.motion != Motion::Hurt {
        pilot.vy = 625.;
    }
    let horizontal = if pilot.motion == Motion::Hurt {
        0.
    } else {
        controls.horizontal
    };
    pos.x = (pos.x + horizontal * 254. * dt).clamp(-444., 444.);
    if horizontal != 0. {
        transform.scale.x = horizontal.signum() * 0.5;
    }
    let old_y = pos.y;
    pilot.vy -= 1330. * dt;
    pos.y += pilot.vy * dt;
    for (l, r, y) in LEDGES {
        if old_y >= y && pos.y <= y && (l..=r).contains(&pos.x) {
            pos.y = y;
            pilot.vy = 0.;
            break;
        }
    }
    if transform.translation != pos {
        transform.translation = pos;
    }
    pilot.invulnerable = (pilot.invulnerable - dt).max(0.);
    pilot.cooldown = (pilot.cooldown - dt).max(0.);
    let touching = rover
        .single()
        .is_ok_and(|hazard| (hazard.translation.x - pos.x).abs() < 34. && pos.y < FLOOR + 29.);
    let motion = if touching && pilot.invulnerable == 0. {
        round.hp -= 1;
        pilot.invulnerable = 1.5;
        if round.hp == 0 {
            Motion::Down
        } else {
            Motion::Hurt
        }
    } else if pilot.motion == Motion::Hurt && !status.is_completed() {
        Motion::Hurt
    } else if pilot.vy > 0. {
        Motion::Jump
    } else if pilot.vy < 0. {
        Motion::Fall
    } else if horizontal != 0. {
        Motion::Walk
    } else {
        Motion::Idle
    };
    if motion != pilot.motion {
        commands.write(DragonBonesCommand::play_config(entity, motion.config()));
        pilot.motion = motion;
    }
    if controls.shoot && pilot.cooldown == 0. && !matches!(motion, Motion::Down | Motion::Hurt) {
        pilot.cooldown = 0.44;
        commands.write(DragonBonesCommand::play_config(
            entity,
            DragonBonesPlayConfig::new("fire")
                .with_play_times(1)
                .with_layer(1)
                .with_group("weapon")
                .with_bone_mask("arm", true)
                .with_reset_to_pose(false)
                .with_display_control(false)
                .with_fade_out_mode(DragonBonesFadeOutMode::SameLayer),
        ));
    }
}

pub(super) fn change_suit(
    controls: Res<Controls>,
    round: Res<Round>,
    db: DragonBonesQuery,
    mut player: Query<(Entity, &mut Pilot), With<DragonBonesInstance>>,
    mut commands: MessageWriter<DragonBonesCommand>,
) {
    if !round.active() {
        return;
    }
    let Ok((entity, mut pilot)) = player.single_mut() else {
        return;
    };
    if controls.skin
        || controls
            .pointer
            .is_some_and(|p| db.contains_point(entity, p) == Ok(true))
    {
        pilot.amber = !pilot.amber;
        commands.write(DragonBonesCommand::replace_skin(
            entity,
            if pilot.amber { "amber" } else { "default" },
        ));
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fire(
    mut events: MessageReader<DragonBonesEvent>,
    mut animation: MessageWriter<DragonBonesCommand>,
    db: DragonBonesQuery,
    player: Query<(Entity, &Pilot, &DragonBonesAnimationStatus)>,
    muzzle: Query<(&GlobalTransform, &DragonBonesAttachmentStatus), With<Muzzle>>,
    relays: Query<Entity, With<Relay>>,
    mut round: ResMut<Round>,
    mut commands: Commands,
) {
    let Ok((entity, pilot, status)) = player.single() else {
        return;
    };
    for event in events.read() {
        if event.entity != entity || event.animation.as_deref() != Some("fire") {
            continue;
        }
        let Some(id) = event.state_id else { continue };
        if status.state(id).is_none_or(|s| s.fading_out) {
            continue;
        }
        if event.event_type() == DragonBonesEventObject::COMPLETE {
            animation.write(DragonBonesCommand::fade_out_for(entity, id, 0.04));
            continue;
        }
        if !round.active()
            || matches!(pilot.motion, Motion::Hurt | Motion::Down)
            || event.event_type() != DragonBonesEventObject::FRAME_EVENT
            || event.event.name != "pulse"
        {
            continue;
        }
        let Ok((tip, DragonBonesAttachmentStatus::Attached)) = muzzle.single() else {
            continue;
        };
        let start = tip.translation().truncate();
        let facing = tip.affine().matrix3.x_axis.x.signum();
        if start.x * facing >= 480. {
            continue;
        }
        let end = Vec2::new(480. * facing, start.y);
        let nearest = relays
            .iter()
            .filter_map(|target| {
                db.intersects_segment(target, start, end)
                    .ok()
                    .flatten()
                    .map(|hit| (target, hit))
            })
            .min_by(|(_, a), (_, b)| a.fraction.total_cmp(&b.fraction));
        let end = if let Some((target, hit)) = nearest {
            commands.entity(target).despawn();
            round.hits += 1;
            hit.point
        } else {
            end
        };
        for (height, alpha) in [(10., 0.3), (3., 1.)] {
            commands.spawn((
                InRound,
                Beam(0.13),
                Sprite::from_color(
                    Color::srgba(0.49, 1., 0.92, alpha),
                    Vec2::new((end.x - start.x).abs(), height),
                ),
                Transform::from_translation(((end + start) * 0.5).extend(7.)),
            ));
        }
    }
}

pub(super) fn expire_beams(
    time: Res<Time>,
    mut commands: Commands,
    mut beams: Query<(Entity, &mut Beam)>,
) {
    for (entity, mut beam) in &mut beams {
        beam.0 -= time.delta_secs();
        if beam.0 <= 0. {
            commands.entity(entity).despawn();
        }
    }
}
