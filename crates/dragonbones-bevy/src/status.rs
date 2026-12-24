//! Game-facing playback snapshots and state identities.
use bevy::prelude::*;
use dragonbones_core::animation::{AnimationState, StateId};
use dragonbones_core::armature::Armature;

use crate::runtime::ArmatureBinding;
use crate::{DragonBonesInstance, DragonBonesPlaybackState, DragonBonesRuntime};

/// Identifies one playback, including the owning armature's build generation.
/// Safe to retain across fades, despawns and armature index reuse in this world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DragonBonesStateId {
    pub(crate) instance: u64,
    pub(crate) state: StateId,
}

impl DragonBonesStateId {
    /// Low-level state id, scoped to one Core animation player.
    #[must_use]
    pub fn core_id(self) -> StateId {
        self.state
    }
}

/// A live animation state in a [`DragonBonesAnimationStatus`] snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct DragonBonesStateStatus {
    pub id: DragonBonesStateId,
    pub animation: String,
    pub group: String,
    pub layer: i32,
    /// Position within the current pass in seconds.
    pub current_time: f64,
    /// Duration of one pass in seconds.
    pub total_time: f64,
    /// Number of completed passes.
    pub current_play_times: i32,
    /// Resolved play count, with zero meaning infinite.
    pub play_times: i32,
    pub weight: f64,
    pub fade_progress: f64,
    pub fading_in: bool,
    pub fading_out: bool,
    pub paused: bool,
    pub stopped: bool,
    pub completed: bool,
    /// Speed that would be used on resume.
    pub desired_speed: f64,
    /// Speed relative to the armature clock. Zero while the playhead is held.
    pub effective_speed: f64,
}

impl DragonBonesStateStatus {
    /// Normalized position. A zero-length clip reports zero, or one once complete.
    #[must_use]
    pub fn progress(&self) -> f64 {
        if self.total_time > 0.0 {
            (self.current_time / self.total_time).clamp(0.0, 1.0)
        } else {
            f64::from(self.completed)
        }
    }

    /// Whether this playhead is advancing, including reverse playback.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.effective_speed != 0.0
    }

    fn read(
        id: DragonBonesStateId,
        state: &AnimationState,
        paused: bool,
        desired_speed: f64,
        inherited: f64,
    ) -> Self {
        let completed = state.is_completed();
        let effective_speed = if paused || completed || !state.playhead_state.advances() {
            0.0
        } else {
            state.time_scale * inherited
        };
        let total_time = state.total_time().max(0.0);
        Self {
            id,
            // The caller fills these using the previous row's buffers.
            animation: String::new(),
            group: String::new(),
            layer: state.layer,
            current_time: state.current_time().clamp(0.0, total_time),
            total_time,
            current_play_times: state.current_play_times(),
            play_times: state.play_times,
            weight: state.weight,
            fade_progress: state.fade_progress,
            fading_in: state.is_fade_in(),
            fading_out: state.is_fade_out(),
            paused,
            stopped: !state.playhead_state.is_playing(),
            completed,
            desired_speed,
            effective_speed,
        }
    }
}

/// Read-only playback view on every built armature, including children.
/// Read after [`crate::DragonBonesSystems::Advance`] for this frame's pose.
/// The primary state is the most recently started live top-level state,
/// also targeted by [`crate::DragonBonesCommand::seek`].
#[derive(Component, Clone, Debug, Default)]
pub struct DragonBonesAnimationStatus {
    primary: Option<usize>,
    states: Vec<DragonBonesStateStatus>,
    rate: f64,
    cached_frame: Option<usize>,
}

impl DragonBonesAnimationStatus {
    #[must_use]
    pub fn current(&self) -> Option<&DragonBonesStateStatus> {
        self.primary.and_then(|index| self.states.get(index))
    }

    /// All states in Core blend order, including outgoing fades.
    #[must_use]
    pub fn states(&self) -> &[DragonBonesStateStatus] {
        &self.states
    }

    #[must_use]
    pub fn state(&self, id: DragonBonesStateId) -> Option<&DragonBonesStateStatus> {
        self.states.iter().find(|s| s.id == id)
    }

    pub fn in_layer(&self, layer: i32) -> impl Iterator<Item = &DragonBonesStateStatus> {
        self.states.iter().filter(move |s| s.layer == layer)
    }

    pub fn in_group<'a>(
        &'a self,
        group: &'a str,
    ) -> impl Iterator<Item = &'a DragonBonesStateStatus> {
        self.states.iter().filter(move |s| s.group == group)
    }

    #[must_use]
    pub fn animation_name(&self) -> Option<&str> {
        self.current().map(|s| s.animation.as_str())
    }

    /// True when any state with this clip name is advancing.
    #[must_use]
    pub fn is_playing(&self, name: &str) -> bool {
        self.states
            .iter()
            .any(|s| s.animation == name && s.is_playing())
    }

    /// Completion of the primary state. An empty armature is not complete.
    #[must_use]
    pub fn is_completed(&self) -> bool {
        self.current().is_some_and(|s| s.completed)
    }

    /// Progress of the primary state, or zero for a static armature.
    #[must_use]
    pub fn progress(&self) -> f64 {
        self.current().map_or(0.0, DragonBonesStateStatus::progress)
    }

    /// Actual configured cache rate. Core keeps the first positive rate.
    #[must_use]
    pub fn cache_frame_rate(&self) -> f64 {
        self.rate
    }

    /// Current sampled frame, including first-time population. None while
    /// blending, masked, or otherwise ineligible for pose caching.
    #[must_use]
    pub fn cache_frame_index(&self) -> Option<usize> {
        self.cached_frame
    }

    #[must_use]
    pub fn uses_cache(&self) -> bool {
        self.cached_frame.is_some()
    }

    fn refresh(
        &mut self,
        arm: &Armature,
        playback: &DragonBonesPlaybackState,
        binding: &ArmatureBinding,
    ) -> bool {
        let primary = arm.animation.primary_state();
        let mut primary_index = None;
        let mut len = 0;
        let mut changed = false;
        for (id, state) in arm.animation.states() {
            if Some(id) == primary {
                primary_index = Some(len);
            }
            let desired_speed = binding.desired_speed(id, playback.time_scale);
            let mut next = DragonBonesStateStatus::read(
                DragonBonesStateId {
                    instance: binding.instance_id,
                    state: id,
                },
                state,
                playback.paused,
                desired_speed,
                arm.animation.inherit_time_scale(),
            );
            if let Some(row) = self.states.get_mut(len) {
                // Compare the scalars separately and reuse both string buffers.
                let animation = std::mem::take(&mut row.animation);
                let group = std::mem::take(&mut row.group);
                changed |= *row != next;
                next.animation = animation;
                next.group = group;
                *row = next;
            } else {
                self.states.push(next);
                changed = true;
            }
            let row = &mut self.states[len];
            if row.animation != state.animation_name {
                row.animation.clone_from(&state.animation_name);
                changed = true;
            }
            if row.group != state.group {
                row.group.clone_from(&state.group);
                changed = true;
            }
            len += 1;
        }
        changed |= self.states.len() != len;
        self.states.truncate(len);
        let rate = arm.cache_frame_rate();
        let frame = usize::try_from(arm.cache_frame_index).ok();
        changed |= self.primary != primary_index || self.rate != rate || self.cached_frame != frame;
        self.primary = primary_index;
        self.rate = rate;
        self.cached_frame = frame;
        changed
    }
}

pub(crate) fn sync_status(
    mut runtime: NonSendMut<DragonBonesRuntime>,
    mut query: Query<(
        Entity,
        &DragonBonesInstance,
        &DragonBonesPlaybackState,
        &mut DragonBonesAnimationStatus,
    )>,
) {
    let (factory, bindings) = runtime.split_mut();
    for (entity, instance, playback, mut status) in &mut query {
        let Some(binding) = bindings
            .get_mut(&instance.armature)
            .filter(|b| b.root == entity)
        else {
            continue;
        };
        let Some(Some(arm)) = factory.armatures.get(instance.armature.index()) else {
            continue;
        };
        binding
            .state_speeds
            .retain(|(id, _)| arm.animation.state(*id).is_some());
        if status
            .bypass_change_detection()
            .refresh(arm, playback, binding)
        {
            status.set_changed();
        }
    }
}
