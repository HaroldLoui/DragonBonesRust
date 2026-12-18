//! AnimationState timeline construction and target refresh.

use std::sync::Arc;

use crate::animation::AnimationUpdateCtx;
use crate::animation::animation_state::{AnimationState, TimelineDirty, TimelineGroup};
use crate::animation::blend_state::{BlendStateKind, BlendTable, bind_blend};
use crate::animation::bone_mask::TargetStatus;
use crate::animation::timeline_states::{
    AnimationTimelineSource, TimelineInstance, TimelineTarget,
};
use crate::armature::bone::BoneRuntime;
use crate::armature::{Bone, Slot};
use crate::core::enums::{TimelineType, binary_offset};
use crate::model::{AnimationData, ArmatureData, TimelineData};

pub(crate) fn rebuild(
    state: &mut AnimationState,
    context: &mut AnimationUpdateCtx<'_>,
    blend_states: &mut BlendTable,
) {
    let Some(source) = state
        .action_timeline
        .as_ref()
        .map(|timeline| timeline.source.clone())
    else {
        return;
    };
    let Some(animation_data) = source.animation_data() else {
        return;
    };
    let host_data = context.armature_data;

    // `AnimationState.ts:822-828`: only `dirty === 2` (`RebuildAll`) rebuilds
    // constraint timelines via `_updateTimelines`; `dirty === 1`
    // (`RefreshTargets`) just re-syncs bone/slot timeline ownership through
    // `_updateBoneAndSlotTimelines` and must not reset the constraint axes.
    if state.timeline_dirty == TimelineDirty::RefreshTargets {
        refresh_targets(
            state,
            context,
            blend_states,
            &source,
            animation_data,
            host_data,
        );
        state.timeline_dirty = TimelineDirty::Clean;
        return;
    }

    state.bone_timelines.clear();
    state.bone_blend_timelines.clear();
    state.slot_timelines.clear();
    state.slot_blend_timelines.clear();
    state.constraint_timelines.clear();

    for constraint in context.constraints.iter() {
        match animation_data.get_constraint_timelines(&constraint.name) {
            Some(timelines) => {
                for timeline in timelines {
                    if timeline.timeline_type == TimelineType::IKConstraint {
                        push_axis(
                            state,
                            &source,
                            host_data,
                            TimelineGroup::Constraint,
                            TimelineType::IKConstraint,
                            TimelineTarget::Constraint(constraint.idx),
                            None,
                            Some(timeline),
                            None,
                            None,
                            false,
                        );
                    }
                }
            }
            None if state.reset_to_pose => {
                push_axis(
                    state,
                    &source,
                    host_data,
                    TimelineGroup::Constraint,
                    TimelineType::IKConstraint,
                    TimelineTarget::Constraint(constraint.idx),
                    None,
                    None,
                    None,
                    None,
                    true,
                );
            }
            None => {}
        }
    }

    for bone in context.bones.iter() {
        if !state.contains_bone_mask(&bone.bone_name) {
            continue;
        }
        create_bone_axes(
            state,
            &source,
            host_data,
            blend_states,
            animation_data,
            bone,
        );
    }

    for id in context.draw_order {
        let slot = &mut context.slots[id.index()];
        let Some(parent_bone) = context.bones.get(slot.parent.index()) else {
            continue;
        };
        if !state.contains_bone_mask(&parent_bone.bone_name) {
            continue;
        }
        create_slot_axes(
            state,
            &source,
            host_data,
            blend_states,
            animation_data,
            slot,
        );
    }

    state.timeline_dirty = TimelineDirty::Clean;
}

/// One target's timeline construction, shared by the full rebuild and the
/// `RefreshTargets` path (`AnimationState.ts:369-494`).
#[allow(clippy::too_many_arguments)]
fn create_bone_axes(
    state: &mut AnimationState,
    source: &Arc<AnimationTimelineSource>,
    host_data: &ArmatureData,
    blend_states: &mut BlendTable,
    animation_data: &AnimationData,
    bone: &Bone,
) {
    match animation_data.get_bone_timelines(&bone.bone_name) {
        Some(timelines) => {
            for timeline in timelines {
                let (group, kind) = match timeline.timeline_type {
                    TimelineType::BoneAll
                    | TimelineType::BoneTranslate
                    | TimelineType::BoneRotate
                    | TimelineType::BoneScale => {
                        (TimelineGroup::Bone, BlendStateKind::BoneTransform)
                    }
                    TimelineType::BoneAlpha => {
                        (TimelineGroup::BoneBlend, BlendStateKind::BoneAlpha)
                    }
                    TimelineType::Surface => (TimelineGroup::BoneBlend, BlendStateKind::Surface),
                    _ => continue,
                };
                let index = bind_blend(blend_states, kind, &bone.bone_name);
                push_axis(
                    state,
                    source,
                    host_data,
                    group,
                    timeline.timeline_type,
                    TimelineTarget::Bone(bone.idx),
                    Some(index),
                    Some(timeline),
                    None,
                    None,
                    false,
                );
            }
        }
        None if state.reset_to_pose => {
            let (group, kind, timeline_type, deform_count) = match &bone.runtime {
                BoneRuntime::Bone => (
                    TimelineGroup::Bone,
                    BlendStateKind::BoneTransform,
                    TimelineType::BoneAll,
                    None,
                ),
                BoneRuntime::Surface(surface) => (
                    TimelineGroup::BoneBlend,
                    BlendStateKind::Surface,
                    TimelineType::Surface,
                    Some(surface.deform_vertices.len()),
                ),
            };
            let index = bind_blend(blend_states, kind, &bone.bone_name);
            push_axis(
                state,
                source,
                host_data,
                group,
                timeline_type,
                TimelineTarget::Bone(bone.idx),
                Some(index),
                None,
                None,
                deform_count,
                true,
            );
        }
        None => {}
    }
}

/// One slot's timeline construction (`AnimationState.ts:496-645`).
#[allow(clippy::too_many_arguments)]
fn create_slot_axes(
    state: &mut AnimationState,
    source: &Arc<AnimationTimelineSource>,
    host_data: &ArmatureData,
    blend_states: &mut BlendTable,
    animation_data: &AnimationData,
    slot: &mut Slot,
) {
    let mut has_display_timeline = false;
    let mut has_color_timeline = false;
    let mut deform_geometries = Vec::new();
    if let Some(timelines) = animation_data.get_slot_timelines(&slot.slot_name) {
        for timeline in timelines {
            match timeline.timeline_type {
                TimelineType::SlotDisplay => {
                    has_display_timeline = true;
                    push_axis(
                        state,
                        source,
                        host_data,
                        TimelineGroup::Slot,
                        TimelineType::SlotDisplay,
                        TimelineTarget::Slot(slot.idx),
                        None,
                        Some(timeline),
                        None,
                        None,
                        false,
                    );
                }
                TimelineType::SlotColor => {
                    has_color_timeline = true;
                    push_axis(
                        state,
                        source,
                        host_data,
                        TimelineGroup::Slot,
                        TimelineType::SlotColor,
                        TimelineTarget::Slot(slot.idx),
                        None,
                        Some(timeline),
                        None,
                        None,
                        false,
                    );
                }
                TimelineType::SlotAlpha | TimelineType::SlotZIndex => {
                    let kind = if timeline.timeline_type == TimelineType::SlotZIndex {
                        BlendStateKind::SlotZIndex
                    } else {
                        BlendStateKind::SlotAlpha
                    };
                    let index = bind_blend(blend_states, kind, &slot.slot_name);
                    push_axis(
                        state,
                        source,
                        host_data,
                        TimelineGroup::SlotBlend,
                        timeline.timeline_type,
                        TimelineTarget::Slot(slot.idx),
                        Some(index),
                        Some(timeline),
                        None,
                        None,
                        false,
                    );
                }
                TimelineType::SlotDeform => {
                    let Some(geometry_offset) =
                        deform_geometry_offset(source, animation_data.frame_int_offset, timeline)
                    else {
                        continue;
                    };
                    let Some((display_index, frame)) = slot
                        .display_frames
                        .iter_mut()
                        .enumerate()
                        .find(|(_, frame)| {
                            frame
                                .get_geometry_data()
                                .is_some_and(|geometry| geometry.offset == geometry_offset)
                        })
                    else {
                        continue;
                    };
                    frame.update_deform_vertices();
                    deform_geometries.push(geometry_offset);
                    let display_name = frame
                        .raw_display_data
                        .as_ref()
                        .map_or(slot.slot_name.as_str(), |display| display.name.as_str());
                    let index = bind_blend(blend_states, BlendStateKind::SlotDeform, display_name);
                    push_axis(
                        state,
                        source,
                        host_data,
                        TimelineGroup::SlotBlend,
                        TimelineType::SlotDeform,
                        TimelineTarget::Slot(slot.idx),
                        Some(index),
                        Some(timeline),
                        Some(display_index),
                        None,
                        false,
                    );
                }
                _ => {}
            }
        }
    }

    if !state.reset_to_pose {
        return;
    }
    if !has_display_timeline {
        push_axis(
            state,
            source,
            host_data,
            TimelineGroup::Slot,
            TimelineType::SlotDisplay,
            TimelineTarget::Slot(slot.idx),
            None,
            None,
            None,
            None,
            true,
        );
    }
    if !has_color_timeline {
        push_axis(
            state,
            source,
            host_data,
            TimelineGroup::Slot,
            TimelineType::SlotColor,
            TimelineTarget::Slot(slot.idx),
            None,
            None,
            None,
            None,
            true,
        );
    }
    for (display_index, frame) in slot.display_frames.iter_mut().enumerate() {
        if frame.deform_vertices.is_empty() {
            continue;
        }
        let Some(geometry) = frame.get_geometry_data() else {
            continue;
        };
        if deform_geometries.contains(&geometry.offset) {
            continue;
        }
        // Pose branch keys by `slot.name` (AnimationState.ts:639); only
        // the animated branch above uses `rawDisplayData.name` (:585).
        let index = bind_blend(blend_states, BlendStateKind::SlotDeform, &slot.slot_name);
        push_axis(
            state,
            source,
            host_data,
            TimelineGroup::SlotBlend,
            TimelineType::SlotDeform,
            TimelineTarget::Slot(slot.idx),
            Some(index),
            None,
            Some(display_index),
            Some(frame.deform_vertices.len()),
            true,
        );
    }
}

/// `_updateBoneAndSlotTimelines` equivalent for `dirty === 1`
/// (`AnimationState.ts:822-828`, body `:369-645`): keep existing axes for
/// still-active targets, drop axes for targets that left the bone mask, and
/// create axes only for targets that have none yet. Constraint timelines are
/// untouched because `_updateTimelines` is not called for this dirty level.
fn refresh_targets(
    state: &mut AnimationState,
    context: &mut AnimationUpdateCtx<'_>,
    blend_states: &mut BlendTable,
    source: &Arc<AnimationTimelineSource>,
    animation_data: &AnimationData,
    host_data: &ArmatureData,
) {
    use TargetStatus::{Inactive, Missing, Present};

    // Tables use stable bone/slot IDs. Draw order only controls the order in
    // which newly activated slot axes are appended.
    let mut targets = std::mem::take(state.bone_mask.target_scratch());
    targets.clear();
    targets.resize(context.bones.len() + context.slots.len(), Inactive);
    let (bones, slots) = targets.split_at_mut(context.bones.len());
    for bone in context.bones.iter() {
        if state.contains_bone_mask(&bone.bone_name) {
            bones[bone.idx.index()] = Missing;
        }
    }
    for slot in context.slots.iter() {
        if bones.get(slot.parent.index()) == Some(&Missing) {
            slots[slot.idx.index()] = Missing;
        }
    }

    // Mark each target while retaining *all* axes in their existing order.
    // This preserves their playback cursors and adjacent axes' blend budget.
    let mut retain = |axis: &TimelineInstance| {
        let status = match axis.target {
            TimelineTarget::Bone(id) => bones.get_mut(id.index()),
            TimelineTarget::Slot(id) => slots.get_mut(id.index()),
            _ => return true,
        };
        if let Some(status) = status
            && *status != Inactive
        {
            *status = Present;
            true
        } else {
            false
        }
    };
    state.bone_timelines.retain(&mut retain);
    state.bone_blend_timelines.retain(&mut retain);
    state.slot_timelines.retain(&mut retain);
    state.slot_blend_timelines.retain(&mut retain);

    for bone in context.bones.iter() {
        if bones[bone.idx.index()] == Missing {
            create_bone_axes(state, source, host_data, blend_states, animation_data, bone);
        }
    }
    for id in context.draw_order {
        if slots[id.index()] == Missing {
            let slot = &mut context.slots[id.index()];
            create_slot_axes(state, source, host_data, blend_states, animation_data, slot);
        }
    }
    *state.bone_mask.target_scratch() = targets;
}

#[allow(clippy::too_many_arguments)]
fn push_axis(
    state: &mut AnimationState,
    source: &Arc<AnimationTimelineSource>,
    host_data: &ArmatureData,
    group: TimelineGroup,
    timeline_type: TimelineType,
    target: TimelineTarget,
    blend_index: Option<usize>,
    timeline_data: Option<&TimelineData>,
    display_frame: Option<usize>,
    deform_count: Option<usize>,
    is_pose: bool,
) {
    let Some(mut timeline) = TimelineInstance::new(
        timeline_type,
        target,
        blend_index,
        timeline_data.cloned(),
        source.clone(),
        state,
        host_data,
        display_frame,
    ) else {
        return;
    };
    if let Some(count) = deform_count {
        timeline.deform_count = count;
    }
    state.push_timeline(group, timeline, is_pose);
}

fn deform_geometry_offset(
    source: &AnimationTimelineSource,
    frame_int_offset: i32,
    timeline: &TimelineData,
) -> Option<i32> {
    let timeline_offset = usize::try_from(timeline.offset).ok()?;
    let root = source.root_info()?;
    let header = usize::try_from(frame_int_offset).ok()?
        + usize::try_from(
            *root
                .ir
                .timeline_array
                .get(timeline_offset + binary_offset::timeline::FRAME_VALUE_COUNT)?,
        )
        .ok()?;
    let mut geometry_offset = *root
        .ir
        .frame_int_array
        .get(header + binary_offset::deform::VERTEX_OFFSET)?;
    if geometry_offset < 0 {
        geometry_offset += 65536;
    }
    Some(geometry_offset)
}

#[cfg(test)]
mod tests {
    use super::rebuild;
    use crate::animation::animation_state::{AnimationState, TimelineDirty};
    use crate::animation::blend_state::BlendTable;
    use crate::animation::timeline_states::TimelineTarget;
    use crate::animation::timeline_states::test_support::{
        ARMATURE, CtxFixture, empty_data, make_state, make_timeline,
    };
    use crate::armature::{ArmatureIdx, Bone, BoneIdx, ConstraintIdx, DisplayFrame, Slot, SlotIdx};
    use crate::core::enums::TimelineType;
    use crate::model::{DisplayData, DisplayKind, GeometryData};
    use std::sync::Arc;

    fn state_with_action(
        data: &Arc<crate::model::DragonBonesData>,
        reset_to_pose: bool,
    ) -> AnimationState {
        let mut state = make_state(data, reset_to_pose);
        let action = make_timeline(
            data,
            &state,
            TimelineType::Action,
            TimelineTarget::Armature(ArmatureIdx(0)),
            None,
        );
        state.action_timeline = Some(action);
        state
    }

    fn host(data: &Arc<crate::model::DragonBonesData>) -> crate::model::ArmatureData {
        data.armatures.get(ARMATURE).expect("armature").clone()
    }

    #[test]
    fn refresh_targets_keeps_constraint_axes_while_rebuild_all_resets_them() {
        // AnimationState.ts:822-828: only dirty==2 runs `_updateTimelines`.
        let data = empty_data();
        let mut state = state_with_action(&data, false);
        let mut constraint_timeline = make_timeline(
            &data,
            &state,
            TimelineType::IKConstraint,
            TimelineTarget::Constraint(ConstraintIdx(0)),
            None,
        );
        constraint_timeline.base.current_time = 0.375;
        state.constraint_timelines.push(constraint_timeline);
        state.timeline_dirty = TimelineDirty::RefreshTargets;

        let mut fixture = CtxFixture::new(host(&data));
        let mut blend_states = BlendTable::default();
        fixture.with_context(|context| rebuild(&mut state, context, &mut blend_states));
        assert_eq!(state.constraint_timelines.len(), 1);
        assert_eq!(state.constraint_timelines[0].base.current_time, 0.375);
        assert_eq!(state.timeline_dirty, TimelineDirty::Clean);

        state.timeline_dirty = TimelineDirty::RebuildAll;
        fixture.with_context(|context| rebuild(&mut state, context, &mut blend_states));
        // No constraint data and no resetToPose pose axis.
        assert!(state.constraint_timelines.is_empty());
    }

    #[test]
    fn mask_refresh_retains_cursors_then_appends_new_slots_in_draw_order() {
        let data = empty_data();
        let mut state = state_with_action(&data, true);
        let mut fixture = CtxFixture::new(host(&data));
        for i in 0..3 {
            fixture.bones.push(Bone {
                idx: BoneIdx(i),
                bone_name: format!("bone{i}"),
                ..Bone::default()
            });
            fixture.slots.push(Slot {
                idx: SlotIdx(i),
                slot_name: format!("slot{i}"),
                parent: BoneIdx(i),
                ..Slot::default()
            });
        }
        let mut blends = BlendTable::default();
        fixture.with_context(|ctx| rebuild(&mut state, ctx, &mut blends));
        // Simulate multiple adjacent axes on one target.
        state
            .bone_timelines
            .insert(1, state.bone_timelines[0].clone());
        state.bone_timelines[0].base.current_time = 0.25;
        state.bone_timelines[1].base.current_time = 0.5;
        state.slot_timelines[0].base.current_time = 0.75;
        state.action_timeline.as_mut().unwrap().base.current_time = 0.375;

        state.add_bone_mask("bone0", false, &fixture.bones);
        fixture.with_context(|ctx| rebuild(&mut state, ctx, &mut blends));
        assert_eq!(state.bone_timelines.len(), 2);
        assert!(
            state
                .slot_timelines
                .iter()
                .all(|t| t.target == TimelineTarget::Slot(SlotIdx(0)))
        );

        state.remove_all_bone_mask();
        fixture.with_context(|ctx| {
            ctx.draw_order = &[SlotIdx(2), SlotIdx(1), SlotIdx(0)];
            rebuild(&mut state, ctx, &mut blends);
        });
        assert_eq!(state.bone_timelines.len(), 4);
        assert_eq!(state.bone_timelines[0].base.current_time, 0.25);
        assert_eq!(state.bone_timelines[1].base.current_time, 0.5);
        assert_eq!(state.slot_timelines[0].base.current_time, 0.75);
        assert_eq!(state.action_timeline.unwrap().base.current_time, 0.375);
        let mut targets: Vec<_> = state.slot_timelines.iter().map(|t| t.target).collect();
        targets.dedup();
        assert_eq!(targets, [0, 2, 1].map(|i| TimelineTarget::Slot(SlotIdx(i))));
    }

    #[test]
    fn pose_deform_blend_key_uses_slot_name_not_display_name() {
        // AnimationState.ts:639 (pose) vs :585 (animated).
        let data = empty_data();
        let mut state = state_with_action(&data, true);
        let mut fixture = CtxFixture::new(host(&data));
        fixture.bones.push(Bone {
            idx: BoneIdx(0),
            bone_name: "bone".to_owned(),
            ..Bone::default()
        });
        let display = DisplayData {
            name: "display".to_owned(),
            kind: DisplayKind::Mesh {
                geometry: GeometryData {
                    offset: 5,
                    ..GeometryData::default()
                },
                texture: None,
            },
            ..DisplayData::default()
        };
        fixture.slots.push(Slot {
            idx: SlotIdx(0),
            slot_name: "slot".to_owned(),
            parent: BoneIdx(0),
            display_frames: vec![DisplayFrame {
                raw_display_data: Some(display.into()),
                deform_vertices: vec![0.0; 4],
                ..DisplayFrame::default()
            }],
            ..Slot::default()
        });

        let mut blend_states = BlendTable::default();
        fixture.with_context(|context| rebuild(&mut state, context, &mut blend_states));

        let deform = state
            .slot_blend_timelines
            .iter()
            .find(|timeline| timeline.timeline_type == TimelineType::SlotDeform)
            .expect("pose deform axis");
        assert!(deform.is_pose);
        assert_eq!(
            deform
                .blend_index
                .and_then(|index| blend_states.get_index(index))
                .map(|(key, _)| key.target_name.as_ref()),
            Some("slot")
        );
        // The animation name also anchors the pose display/color axes.
        assert_eq!(state.animation_timelines.len(), 0);
    }
}
