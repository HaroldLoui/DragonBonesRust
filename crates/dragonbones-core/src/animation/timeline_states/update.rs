//! Fixed-order timeline group dispatch and per-frame BlendState allocation.

use crate::animation::AnimationUpdateCtx;
use crate::animation::animation_state::{
    AnimationState, FadeState, SubFadeState, TIMELINE_GROUP_UPDATE_ORDER, TimelineGroup,
};
use crate::animation::blend_state::BlendTable;
use crate::animation::timeline_state::ActionTimelineTime;

use super::{TimelineInstance, TimelineTarget};

pub(crate) fn update_groups(
    state: &mut AnimationState,
    context: &mut AnimationUpdateCtx<'_>,
    blend_states: &mut BlendTable,
    action_time: Option<ActionTimelineTime>,
    update_bone_timeline: bool,
) {
    let state_time = state.time;
    let play_times = state.play_times;
    let playhead_state = state.playhead_state.bits();
    let weight_result = state.weight_result;
    let layer = state.layer;
    let display_control = state.display_control;
    // 仅 displayControl 分支需要状态名；这里把名字临时取出再放回，
    // 避免每帧 clone，同时不长时间借用整个 state。
    let state_name = if display_control {
        std::mem::take(&mut state.name)
    } else {
        String::new()
    };
    let state_group = if display_control {
        std::mem::take(&mut state.group)
    } else {
        String::new()
    };
    let fade_state = state.fade_state;
    let sub_fade_state = state.sub_fade_state;
    let fade_progress = state.fade_progress;
    let blend_dirty =
        state.fade_state != FadeState::Complete || state.sub_fade_state == SubFadeState::Fading;

    for group in TIMELINE_GROUP_UPDATE_ORDER {
        // Cached transforms do not contain bone alpha or surface vertices.
        // Their auxiliary axes still run when the matrix row is a hit.
        if group == TimelineGroup::Bone && !update_bone_timeline {
            continue;
        }
        let timelines = state.timeline_group_mut(group);
        let mut previous_bone_index = None;
        let mut previous_bone_blend = (false, 0, 0.0);

        for timeline in timelines {
            let active =
                timeline.base.play_state <= super::super::timeline_state::TimelinePlayState::Play;
            if active {
                let Some((time_changed, frame_changed)) =
                    timeline.update_values(state_time, play_times, playhead_state, action_time)
                else {
                    continue;
                };
                let _ = (time_changed, frame_changed);
            }

            match group {
                TimelineGroup::Bone => {
                    let Some(index) = timeline.blend_index else {
                        continue;
                    };
                    // Adjacent axes for one bone share a single layer update.
                    if previous_bone_index != Some(index) {
                        previous_bone_blend =
                            update_blend(blend_states, index, layer, weight_result);
                        if previous_bone_blend.1 == 1 {
                            reset_bone_target(timeline, context);
                        }
                    }
                    let (blend, dirty, blend_weight) = previous_bone_blend;
                    if blend {
                        super::bone::blend_transform(
                            timeline,
                            context,
                            blend_weight,
                            dirty,
                            blend_dirty,
                        );
                    }
                    previous_bone_index = Some(index);
                }
                TimelineGroup::BoneBlend => {
                    let Some(index) = timeline.blend_index else {
                        continue;
                    };
                    let (blend, dirty, weight) =
                        update_blend(blend_states, index, layer, weight_result);
                    if blend {
                        super::bone::blend_auxiliary(timeline, context, weight, dirty, blend_dirty);
                    }
                }
                TimelineGroup::Slot if display_control => {
                    let allowed = match timeline.target {
                        TimelineTarget::Slot(target) => {
                            context.slots.get(target.index()).is_some_and(|slot| {
                                slot.display_controller.as_ref().is_none_or(|controller| {
                                    controller == &state_name || controller == &state_group
                                })
                            })
                        }
                        _ => false,
                    };
                    if allowed {
                        super::slot::update_direct(
                            timeline,
                            context,
                            active,
                            fade_state,
                            sub_fade_state,
                            fade_progress,
                        );
                    }
                }
                TimelineGroup::Slot => {}
                TimelineGroup::SlotBlend if active => {
                    let Some(index) = timeline.blend_index else {
                        continue;
                    };
                    let (blend, dirty, weight) =
                        update_blend(blend_states, index, layer, weight_result);
                    if blend {
                        super::slot::blend(timeline, context, weight, dirty, blend_dirty);
                    }
                }
                TimelineGroup::SlotBlend => {}
                TimelineGroup::Constraint if active => {
                    super::constraint::update(timeline, context);
                }
                TimelineGroup::Constraint => {}
                TimelineGroup::Animation if active => {
                    super::animation::update(timeline);
                }
                TimelineGroup::Animation => {}
            }
        }
    }

    if display_control {
        state.name = state_name;
        state.group = state_group;
    }
}

fn update_blend(
    states: &mut BlendTable,
    index: usize,
    layer: i32,
    weight: f64,
) -> (bool, u32, f64) {
    let state = &mut states[index];
    (state.update(layer, weight), state.dirty, state.blend_weight)
}

fn reset_bone_target(timeline: &TimelineInstance, context: &mut AnimationUpdateCtx<'_>) {
    let TimelineTarget::Bone(bone_idx) = timeline.target else {
        return;
    };
    let Some(bone) = context.bones.get_mut(bone_idx.index()) else {
        return;
    };
    bone.animation_pose = crate::geom::Transform::default();
}
