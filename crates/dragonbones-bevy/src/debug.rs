//! Optional game and editor overlays. The regular plugin does not add gizmo systems.
use bevy::math::Affine3A;
use bevy::prelude::*;
use dragonbones_core::model::{BoundingBoxData, BoundingBoxKind};

use crate::spatial::logical_slot_transform;
use crate::{DragonBonesInstance, DragonBonesRuntime, DragonBonesSystems};

/// Add after Bevy's DefaultPlugins and [`crate::DragonBonesPlugin`].
/// The overlay uses the same synchronized transforms as gameplay queries.
pub struct DragonBonesDebugPlugin;

/// Toggle the overlay or individual layers without rebuilding armatures.
#[derive(Resource, Debug, Clone, Copy)]
pub struct DragonBonesDebugConfig {
    pub enabled: bool,
    pub bones: bool,
    pub slots: bool,
    pub bounds: bool,
}

impl Default for DragonBonesDebugConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bones: true,
            slots: true,
            bounds: true,
        }
    }
}

impl Plugin for DragonBonesDebugPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DragonBonesDebugConfig>().add_systems(
            PostUpdate,
            draw.after(DragonBonesSystems::SyncAttachments)
                .run_if(|config: Res<DragonBonesDebugConfig>| config.enabled),
        );
    }
}

fn draw(
    config: Res<DragonBonesDebugConfig>,
    mut gizmos: Gizmos,
    runtime: NonSend<DragonBonesRuntime>,
    rigs: Query<(&DragonBonesInstance, &GlobalTransform, &Visibility)>,
) {
    for (instance, root, visibility) in &rigs {
        if *visibility == Visibility::Hidden {
            continue;
        }
        let Some(arm) = runtime.armature(instance.armature) else {
            continue;
        };
        if config.bones {
            let joint = |index: usize| {
                let m = arm.bones[index].global_transform_matrix;
                root.transform_point(Vec3::new(m.tx as f32, m.ty as f32, 0.))
                    .truncate()
            };
            for (index, bone) in arm.bones.iter().enumerate() {
                let at = joint(index);
                gizmos.circle_2d(
                    Isometry2d::from_translation(at),
                    1.8,
                    Color::srgb(1.0, 0.45, 0.2),
                );
                if let Some(parent) = bone.parent {
                    gizmos.line_2d(joint(parent.index()), at, Color::srgb(0.15, 0.85, 0.9));
                }
            }
        }
        for slot in arm.get_slots() {
            let Ok(local) = logical_slot_transform(arm, slot) else {
                continue;
            };
            let world = root.affine() * local;
            if config.slots {
                gizmos.circle_2d(
                    Isometry2d::from_translation(world.translation.truncate()),
                    1.2,
                    Color::srgb(0.9, 0.3, 0.9),
                );
            }
            if config.bounds
                && let Some(bounds) = &slot.bounding_box_data
            {
                draw_bounds(&mut gizmos, world, bounds);
            }
        }
    }
}

fn draw_bounds(gizmos: &mut Gizmos, world: Affine3A, bounds: &BoundingBoxData) {
    // Transform the outline itself to preserve shear and reflected scales.
    let project = |p: Vec2| world.transform_point3(p.extend(0.)).truncate();
    let half = Vec2::new(bounds.width as f32, bounds.height as f32) * 0.5;
    let color = Color::srgb(1., 0.85, 0.12);
    match &bounds.kind {
        BoundingBoxKind::Rectangle => {
            let corner = Vec2::new(half.x, -half.y);
            gizmos.linestrip_2d(
                [-half, corner, half, -corner, -half]
                    .into_iter()
                    .map(project),
                color,
            );
        }
        BoundingBoxKind::Ellipse => {
            gizmos.linestrip_2d(
                (0..=48).map(|i| {
                    let angle = std::f32::consts::TAU * i as f32 / 48.;
                    project(Vec2::from_angle(angle) * half)
                }),
                color,
            );
        }
        BoundingBoxKind::Polygon { vertices, .. } => {
            let points = vertices.as_chunks::<2>().0;
            if let Some(first) = points.first() {
                gizmos.linestrip_2d(
                    points
                        .iter()
                        .chain([first])
                        .map(|[x, y]| project(Vec2::new(*x as f32, *y as f32))),
                    color,
                );
            }
        }
    }
}
