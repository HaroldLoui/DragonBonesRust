//! Named entity and position queries for gameplay. All reads are immutable.
//! A logical slot matrix can be derived from its current parent even for a
//! bounding-box-only slot that skips the renderer's transform update.
use bevy::ecs::system::SystemParam;
use bevy::math::{Affine2, Affine3A, DVec2};
use bevy::prelude::*;
use dragonbones_core::armature::{Armature, Slot};
use dragonbones_core::geom::{ColorTransform, Point};
use dragonbones_core::model::{BoundingBoxData, BoundingBoxKind, DisplayKind};

use crate::runtime::ArmatureBinding;
use crate::{DragonBonesInstance, DragonBonesRuntime, DragonBonesSlot, matrix_to_affine3a};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DragonBonesQueryError {
    #[error("entity has no built DragonBones armature")]
    MissingInstance,
    #[error("armature or slot binding no longer belongs to this entity")]
    StaleBinding,
    #[error("bone not found")]
    BoneNotFound,
    #[error("slot not found")]
    SlotNotFound,
    #[error("the projected XY transform cannot be inverted")]
    NonInvertible,
    #[error("coordinates must be finite")]
    InvalidPoint,
    #[error("invalid bounding box")]
    InvalidBounds,
}

use DragonBonesQueryError as Error;

/// First contact along a world-space segment. If the starting point is
/// contained, the fraction is zero and there is no boundary normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragonBonesHit {
    pub slot_entity: Entity,
    pub point: Vec2,
    pub normal: Option<Vec2>,
    pub fraction: f32,
}

/// Borrowed display information in draw order.
pub struct DragonBonesSlotInfo<'a> {
    pub name: &'a str,
    pub color: ColorTransform,
    pub visible: bool,
    pub display_index: i32,
    pub display_count: usize,
    slot: &'a Slot,
}

impl<'a> DragonBonesSlotInfo<'a> {
    /// Effective display after a named override. Replacing a display does
    /// not change the index selected by the animation timeline.
    #[must_use]
    pub fn current_display_name(&self) -> Option<&'a str> {
        let frame = self.slot.display_frames.get(self.slot.display_frame?)?;
        let display = frame
            .display_data
            .as_ref()
            .or(frame.raw_display_data.as_ref())?;
        if frame.display.is_none()
            && !matches!(
                display.kind,
                DisplayKind::BoundingBox { .. } | DisplayKind::Path { .. }
            )
        {
            return None;
        }
        Some(display.name.as_str())
    }

    /// Original display name for an index in the current skin.
    #[must_use]
    pub fn display_name(&self, index: usize) -> Option<&'a str> {
        let frame = self.slot.display_frames.get(index)?;
        let display = frame
            .raw_display_data
            .as_ref()
            .or(frame.display_data.as_ref())?;
        Some(display.name.as_str())
    }
}

/// Read-only system parameter. Use after [`crate::DragonBonesSystems::SyncTransforms`]
/// in PostUpdate for this frame's world matrices. Queries run on the main
/// thread with the Core runtime. No mutable factory access is required.
///
/// Logical transforms include the root's actual GlobalTransform (including a
/// nested root's inherited depth), without adding a slot's render sort bias.
/// Point and segment methods operate in projected world XY.
#[derive(SystemParam)]
pub struct DragonBonesQuery<'w, 's> {
    runtime: NonSend<'w, DragonBonesRuntime>,
    roots: Query<'w, 's, (&'static DragonBonesInstance, &'static GlobalTransform)>,
    slots: Query<
        'w,
        's,
        (
            &'static DragonBonesSlot,
            &'static ChildOf,
            &'static GlobalTransform,
        ),
    >,
    visibility: Query<'w, 's, (Option<&'static Visibility>, Option<&'static ChildOf>)>,
}

struct View<'a> {
    arm: &'a Armature,
    binding: &'a ArmatureBinding,
    world: Affine3A,
}

impl View<'_> {
    fn slot(&self, name: &str) -> Result<&Slot, Error> {
        self.arm
            .get_slot(name)
            .map(|id| &self.arm.slots[id.index()])
            .ok_or(Error::SlotNotFound)
    }
}

pub(crate) fn logical_slot_transform(arm: &Armature, slot: &Slot) -> Result<Affine3A, Error> {
    let bone = arm
        .bones
        .get(slot.parent.index())
        .ok_or(Error::BoneNotFound)?;
    // Follow Core's lazy matrix update without clearing its dirty flags.
    // Weighted meshes and bounding-box displays skip that update altogether.
    let matrix = if slot.transform_dirty || slot.display.is_none() || slot.geometry_data.is_some() {
        let mut matrix = slot.local_matrix;
        matrix.concat(&bone.get_global_transform_matrix(slot.global.x, slot.global.y));
        matrix
    } else {
        slot.global_transform_matrix
    };
    Ok(matrix_to_affine3a(&matrix, 0.0))
}

fn xy(m: Affine3A) -> Affine2 {
    Affine2::from_cols(
        m.matrix3.x_axis.truncate(),
        m.matrix3.y_axis.truncate(),
        m.translation.truncate(),
    )
}

fn inverse(m: Affine2) -> Result<Affine2, Error> {
    let determinant = m.matrix2.determinant();
    if !determinant.is_finite() || determinant == 0.0 {
        return Err(Error::NonInvertible);
    }
    let inverse = m.inverse();
    inverse
        .is_finite()
        .then_some(inverse)
        .ok_or(Error::NonInvertible)
}

fn point(value: Vec2) -> Result<Vec2, Error> {
    value
        .is_finite()
        .then_some(value)
        .ok_or(Error::InvalidPoint)
}

impl DragonBonesQuery<'_, '_> {
    fn view(&self, entity: Entity) -> Result<View<'_>, Error> {
        let (instance, global) = self.roots.get(entity).map_err(|_| Error::MissingInstance)?;
        let binding = self
            .runtime
            .bindings
            .get(&instance.armature)
            .filter(|binding| binding.root == entity)
            .ok_or(Error::StaleBinding)?;
        let arm = self
            .runtime
            .armature(instance.armature)
            .ok_or(Error::StaleBinding)?;
        Ok(View {
            arm,
            binding,
            world: global.affine(),
        })
    }

    fn bound_slot(&self, view: &View<'_>, slot: &Slot) -> Result<Entity, Error> {
        let (entity, _) = view
            .binding
            .slots
            .get(slot.idx.index())
            .ok_or(Error::StaleBinding)?;
        let (marker, parent, _) = self.slots.get(*entity).map_err(|_| Error::StaleBinding)?;
        if parent.parent() != view.binding.root
            || marker.armature != view.arm.idx
            || marker.slot != slot.idx
        {
            return Err(Error::StaleBinding);
        }
        Ok(*entity)
    }

    pub fn bone_count(&self, entity: Entity) -> Result<usize, Error> {
        Ok(self.view(entity)?.arm.bones.len())
    }

    pub fn slots(
        &self,
        entity: Entity,
    ) -> Result<impl DoubleEndedIterator<Item = DragonBonesSlotInfo<'_>>, Error> {
        Ok(self
            .view(entity)?
            .arm
            .get_slots()
            .map(|slot| DragonBonesSlotInfo {
                name: &slot.slot_name,
                color: slot.color_transform,
                visible: slot.visible,
                display_index: slot.display_index,
                display_count: slot.display_frames.len(),
                slot,
            }))
    }

    pub fn bone_world_transform(&self, entity: Entity, name: &str) -> Result<Affine3A, Error> {
        let view = self.view(entity)?;
        let id = view.arm.get_bone(name).ok_or(Error::BoneNotFound)?;
        Ok(view.world
            * matrix_to_affine3a(&view.arm.bones[id.index()].global_transform_matrix, 0.0))
    }

    /// Logical display pivot, including the bone transform on weighted slots.
    pub fn slot_world_transform(&self, entity: Entity, name: &str) -> Result<Affine3A, Error> {
        let view = self.view(entity)?;
        let slot = view.slot(name)?;
        self.bound_slot(&view, slot)?;
        Ok(view.world * logical_slot_transform(view.arm, slot)?)
    }

    /// Actual mesh entity, independent of its current draw rank.
    pub fn slot_entity(&self, entity: Entity, name: &str) -> Result<Entity, Error> {
        let view = self.view(entity)?;
        self.bound_slot(&view, view.slot(name)?)
    }

    /// The mesh's current world matrix including its sorting offset. Skinned
    /// vertices are already in armature space, so this can differ from the pivot.
    pub fn slot_render_transform(&self, entity: Entity, name: &str) -> Result<Affine3A, Error> {
        let slot = self.slot_entity(entity, name)?;
        Ok(self
            .slots
            .get(slot)
            .map_err(|_| Error::StaleBinding)?
            .2
            .affine())
    }

    pub fn armature_to_world(&self, entity: Entity, local: Vec2) -> Result<Vec2, Error> {
        point(xy(self.view(entity)?.world).transform_point2(point(local)?))
    }

    pub fn world_to_armature(&self, entity: Entity, world: Vec2) -> Result<Vec2, Error> {
        point(inverse(xy(self.view(entity)?.world))?.transform_point2(point(world)?))
    }

    /// Check visibility without relying on the optional render visibility plugin.
    fn visible(&self, mut entity: Entity) -> bool {
        while let Ok((visibility, parent)) = self.visibility.get(entity) {
            match visibility {
                Some(Visibility::Hidden) => return false,
                Some(Visibility::Visible) => return true,
                _ => {}
            }
            let Some(parent) = parent else { break };
            entity = parent.parent();
        }
        true
    }

    /// Only authored bounding boxes participate. Hidden roots, bones and
    /// logical slots are skipped. A non-rendering box is still a hit target.
    pub fn contains_point(&self, entity: Entity, world: Vec2) -> Result<bool, Error> {
        Ok(self.hit_point(entity, world)?.is_some())
    }

    /// The frontmost visible slot containing the world point, including edges.
    pub fn hit_point(&self, entity: Entity, world: Vec2) -> Result<Option<Entity>, Error> {
        Ok(self
            .intersects_segment(entity, world, world)?
            .map(|hit| hit.slot_entity))
    }

    /// Nearest visible contact. Equal distances favor the higher draw rank.
    /// A zero-length segment is a point test. Nested armatures are queried
    /// using their own entities.
    pub fn intersects_segment(
        &self,
        entity: Entity,
        start: Vec2,
        end: Vec2,
    ) -> Result<Option<DragonBonesHit>, Error> {
        let view = self.view(entity)?;
        point(start)?;
        point(end)?;
        let to_armature = inverse(xy(view.world))?;
        if !self.visible(entity) {
            return Ok(None);
        }
        let mut best: Option<DragonBonesHit> = None;
        for slot in view.arm.get_slots().rev() {
            let Some(bounds) = slot.bounding_box_data.as_deref() else {
                continue;
            };
            if !slot.visible
                || slot.display_index < 0
                || !view
                    .arm
                    .bones
                    .get(slot.parent.index())
                    .is_some_and(|b| b.visible)
            {
                continue;
            }
            let to_local = inverse(xy(logical_slot_transform(view.arm, slot)?))? * to_armature;
            let a = point(to_local.transform_point2(start))?;
            let b = point(to_local.transform_point2(end))?;
            let Some((fraction, normal)) = contact(bounds, a, b)? else {
                continue;
            };
            if best.is_some_and(|hit| hit.fraction <= fraction) {
                continue;
            }
            best = Some(DragonBonesHit {
                slot_entity: self.bound_slot(&view, slot)?,
                point: start.lerp(end, fraction),
                // A normal is a covector, including under reflections and shear.
                normal: normal.and_then(|n| (to_local.matrix2.transpose() * n).try_normalize()),
                fraction,
            });
            if fraction == 0.0 {
                break;
            }
        }
        Ok(best)
    }
}

fn contact(
    bounds: &BoundingBoxData,
    a: Vec2,
    b: Vec2,
) -> Result<Option<(f32, Option<Vec2>)>, Error> {
    if !bounds.width.is_finite()
        || !bounds.height.is_finite()
        || bounds.width <= 0.0
        || bounds.height <= 0.0
    {
        return Err(Error::InvalidBounds);
    }
    if let BoundingBoxKind::Polygon { vertices, .. } = &bounds.kind {
        return polygon_contact(vertices, a.as_dvec2(), b.as_dvec2());
    }
    if bounds.contains_point(f64::from(a.x), f64::from(a.y)) {
        return Ok(Some((0., None)));
    }
    if a == b {
        return Ok(None);
    }
    let mut first = Point::default();
    let mut last = Point::default();
    let mut angles = Point::default();
    let count = bounds.intersects_segment(
        f64::from(a.x),
        f64::from(a.y),
        f64::from(b.x),
        f64::from(b.y),
        Some(&mut first),
        Some(&mut last),
        Some(&mut angles),
    );
    if count < 0 {
        return Ok(Some((0., None)));
    }
    if count == 0 {
        return Ok(None);
    }
    let delta = b.as_dvec2() - a.as_dvec2();
    let offset = DVec2::new(first.x, first.y) - a.as_dvec2();
    let fraction = offset.dot(delta) / delta.length_squared();
    if !fraction.is_finite() {
        return Err(Error::InvalidBounds);
    }
    let normal = angles
        .x
        .is_finite()
        .then(|| Vec2::from_angle(angles.x as f32));
    Ok(Some((fraction.clamp(0., 1.) as f32, normal)))
}

/// Core mirrors the reference runtime, which compares a point against the
/// polygon's width as an absolute coordinate and perturbs axis-aligned rays.
/// Gameplay needs closed edges, an outward normal for either winding and the
/// first contact measured along the original segment, including vertical ones.
fn polygon_contact(
    vertices: &[f64],
    a: DVec2,
    b: DVec2,
) -> Result<Option<(f32, Option<Vec2>)>, Error> {
    let (points, remainder) = vertices.as_chunks::<2>();
    if points.len() < 3 || !remainder.is_empty() {
        return Err(Error::InvalidBounds);
    }
    let direction = b - a;
    let mut previous = DVec2::from_array(points[points.len() - 1]);
    let mut area = 0.;
    let mut inside = false;
    let mut boundary = false;
    let mut nearest = f64::INFINITY;
    let mut normal = DVec2::ZERO;
    for &coords in points {
        let p = previous;
        let q = DVec2::from_array(coords);
        previous = q;
        let edge = q - p;
        if edge == DVec2::ZERO {
            continue;
        }
        area += p.perp_dot(q);
        let offset = a - p;
        let side = edge.perp_dot(offset);
        boundary |= side == 0. && offset.dot(a - q) <= 0.;
        // Count each vertex at most once on a horizontal ray from a.
        if (p.y > a.y) != (q.y > a.y) && (side > 0.) == (edge.y > 0.) {
            inside = !inside;
        }
        let determinant = direction.perp_dot(edge);
        if determinant == 0. {
            // A collinear entry from outside also touches an adjacent edge.
            continue;
        }
        let t = side / determinant;
        let u = direction.perp_dot(offset) / determinant;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) && t < nearest {
            nearest = t;
            normal = -edge.perp();
        }
    }
    if !area.is_finite() || area == 0. {
        return Err(Error::InvalidBounds);
    }
    if inside || boundary {
        return Ok(Some((0., None)));
    }
    Ok(nearest.is_finite().then(|| {
        let outward = normal * area.signum();
        (nearest as f32, outward.try_normalize().map(|n| n.as_vec2()))
    }))
}
