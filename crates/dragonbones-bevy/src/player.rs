//! Runtime animation commands for built armatures.
//!
//! The adapter builds armatures from ECS data, but animation playback is a
//! runtime concern: switching clips, stopping, pausing, changing speed. Instead
//! of exposing the non-send [`crate::DragonBonesRuntime`] factory to game code,
//! the adapter accepts [`DragonBonesCommand`] messages that target an armature
//! root entity:
//!
//! ```rust,no_run
//! use bevy::prelude::*;
//! use dragonbones_bevy::prelude::*;
//!
//! fn switch(mut commands: MessageWriter<DragonBonesCommand>, root: Entity) {
//!     commands.write(DragonBonesCommand::play(root, "walk"));
//! }
//! ```
//!
//! Commands are consumed at the start of [`crate::DragonBonesSystems::Advance`].
//! Send them after [`crate::DragonBonesSystems::Setup`] and before Advance
//! to control a newly ready armature in the same frame.

use crate::DragonBonesStateId;
use bevy::prelude::*;
use dragonbones_core::core::enums::AnimationFadeOutMode;
use dragonbones_core::geom::ColorTransform;

use crate::asset::{AtlasAsset, SkeletonAsset};

/// Configuration for starting an animation with fade/seek/speed options.
///
/// Mirrors the subset of core [`dragonbones_core::model::AnimationConfig`] that the adapter exposes;
/// unset behaviour keeps Core defaults. Start with [`Self::new`]. To overlay
/// an animation, specify a separate layer and [`AnimationFadeOutMode::SameLayer`].
#[derive(Clone, Debug, PartialEq)]
pub struct DragonBonesPlayConfig {
    /// Animation name in the skeleton data.
    pub animation: String,
    /// Negative values inherit the clip's authored play count. Zero loops
    /// forever, positive values play that many times. Zero-frame clips play once.
    pub play_times: i32,
    /// Fade-in duration in seconds; `0.0` starts immediately.
    pub fade_in_time: f64,
    /// Playback speed multiplier (`1.0` = authored speed). `None` inherits the
    /// armature's [`crate::DragonBonesPlaybackState::time_scale`], so a speed set by
    /// `SetSpeed` is not silently reset by a later `PlayConfig`.
    pub time_scale: Option<f64>,
    /// Start position inside the animation, in seconds; `0.0` starts at the
    /// beginning.
    pub position: f64,
    pub layer: i32,
    pub group: String,
    pub weight: f64,
    /// Forward Core's additive flag, including its pose-cache exclusion.
    /// Core currently uses the ordinary weighted transform calculation.
    pub additive: bool,
    pub fade_out_mode: AnimationFadeOutMode,
    pub reset_to_pose: bool,
    pub display_control: bool,
    /// Each entry is a bone name and whether to include descendants.
    pub bone_mask: Vec<(String, bool)>,
}

impl DragonBonesPlayConfig {
    /// Start at zero without a fade, using the clip's authored count.
    #[must_use]
    pub fn new(animation: impl Into<String>) -> Self {
        Self {
            animation: animation.into(),
            play_times: -1,
            fade_in_time: 0.0,
            time_scale: None,
            position: 0.0,
            layer: 0,
            group: String::new(),
            weight: 1.0,
            additive: false,
            fade_out_mode: AnimationFadeOutMode::All,
            reset_to_pose: true,
            display_control: true,
            bone_mask: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_play_times(mut self, play_times: i32) -> Self {
        self.play_times = play_times;
        self
    }

    #[must_use]
    pub fn with_fade_in_time(mut self, seconds: f64) -> Self {
        self.fade_in_time = seconds;
        self
    }

    #[must_use]
    pub fn with_time_scale(mut self, time_scale: f64) -> Self {
        self.time_scale = Some(time_scale);
        self
    }

    #[must_use]
    pub fn with_position(mut self, seconds: f64) -> Self {
        self.position = seconds;
        self
    }

    #[must_use]
    pub fn with_layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    #[must_use]
    pub fn with_group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }

    #[must_use]
    pub fn with_weight(mut self, weight: f64) -> Self {
        self.weight = weight;
        self
    }

    #[must_use]
    pub fn with_additive(mut self, additive: bool) -> Self {
        self.additive = additive;
        self
    }

    #[must_use]
    pub fn with_fade_out_mode(mut self, fade_out_mode: AnimationFadeOutMode) -> Self {
        self.fade_out_mode = fade_out_mode;
        self
    }

    #[must_use]
    pub fn with_reset_to_pose(mut self, reset_to_pose: bool) -> Self {
        self.reset_to_pose = reset_to_pose;
        self
    }

    #[must_use]
    pub fn with_display_control(mut self, display_control: bool) -> Self {
        self.display_control = display_control;
        self
    }

    /// Add a bone to the initial allow-list. An empty mask allows all bones.
    #[must_use]
    pub fn with_bone_mask(mut self, bone: impl Into<String>, recursive: bool) -> Self {
        self.bone_mask.push((bone.into(), recursive));
        self
    }
}

/// Select one playback or all currently active states on a layer or in a group.
/// An empty selection reports [`DragonBonesCommandErrorKind::StateNotFound`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragonBonesTarget {
    State(DragonBonesStateId),
    Layer(i32),
    Group(String),
}

impl From<DragonBonesStateId> for DragonBonesTarget {
    fn from(value: DragonBonesStateId) -> Self {
        Self::State(value)
    }
}

/// Operations that can be limited to selected playbacks.
#[derive(Clone, Debug, PartialEq)]
pub enum DragonBonesStateAction {
    Seek(f64),
    SetSpeed(f64),
    SetWeight(f64),
    FadeOut(f64),
    AddBoneMask { bone: String, recursive: bool },
    RemoveBoneMask { bone: String, recursive: bool },
    ClearBoneMask,
}

/// What to do to the target armature's animation state.
#[derive(Clone, Debug, PartialEq)]
pub enum DragonBonesAction {
    /// Play a named animation (or the data's default). Negative counts
    /// inherit the authored count, zero loops and positive counts are finite.
    Play {
        animation: Option<String>,
        play_times: i32,
    },
    /// Play with fade/seek/speed options.
    PlayConfig(DragonBonesPlayConfig),
    /// Apply a control to a specific state, layer, or group.
    Control {
        target: DragonBonesTarget,
        action: DragonBonesStateAction,
    },
    /// Request the first positive cache rate, in Hz.
    SetCacheFrameRate(f64),
    /// Stop every animation on this armature.
    Stop,
    /// Freeze the current animation states (`time_scale = 0`); the armature-level
    /// playback state remembers the desired speed, and clips started while paused
    /// stay frozen until [`Self::Resume`].
    Pause,
    /// Unpause and restore the remembered armature speed (`1.0` unless changed by
    /// [`Self::SetSpeed`] / [`Self::PlayConfig`]); use `SetSpeed` afterwards for a
    /// different speed.
    Resume,
    /// Set the playback speed of every active animation state.
    SetSpeed(f64),
    /// Move the current animation's playhead to `position` seconds without
    /// restarting it. A paused armature stays paused.
    Seek { position: f64 },
    /// Move the current animation's playhead to `fraction` (0..=1) of its
    /// duration.
    SeekProgress { fraction: f64 },
    /// Set the play count of every active state (negative inherits, zero loops forever).
    SetLoop { play_times: i32 },
    /// Set the animation layer of every active state.
    SetLayer { layer: i32 },
    /// Set the animation group of every active state.
    SetGroup { group: String },
    /// Fade in a named animation.
    FadeIn { animation: String, duration: f64 },
    /// Fade out every active state.
    FadeOut { duration: f64 },
    /// Set a slot's color multiplier/offset (`ColorTransform`).
    SetSlotTint { slot: String, color: ColorTransform },
    /// Show or hide one slot.
    SetSlotVisible { slot: String, visible: bool },
    /// Set the armature-wide alpha multiplier.
    SetArmatureAlpha(f64),
    /// Flip the armature horizontally and/or vertically.
    SetFlip {
        flip_x: Option<bool>,
        flip_y: Option<bool>,
    },
    /// Replace one atlas page's parsing data and image at runtime.
    ReplaceAtlas {
        page: usize,
        atlas: Handle<crate::asset::AtlasAsset>,
    },
    /// Replace the armature's skin with another skin from the same skeleton data
    /// (A1: same atlas only; a skin with armature displays is rejected).
    ReplaceSkin { skin: String },
    /// Replace the armature's skin with a skin from another skeleton/data and
    /// atlas set.
    ReplaceSkinFrom {
        source_armature: String,
        skin: String,
        skeleton: Handle<SkeletonAsset>,
        atlases: Vec<Handle<AtlasAsset>>,
    },
    /// Replace one slot's display with a named display from the default skin, or
    /// clear it with `None`.
    ReplaceDisplay {
        slot: String,
        display: Option<String>,
    },
}

/// One animation command addressed to an armature root entity.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct DragonBonesCommand {
    /// The entity carrying [`crate::DragonBonesArmature`] / [`crate::DragonBonesInstance`].
    pub armature: Entity,
    pub action: DragonBonesAction,
}

impl DragonBonesCommand {
    /// Select the skeleton's default clip, even if another clip is playing.
    #[must_use]
    pub fn play_default(armature: Entity) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Play {
                animation: None,
                play_times: -1,
            },
        }
    }

    #[must_use]
    pub fn play_once(armature: Entity, animation: impl Into<String>) -> Self {
        Self::play_times(armature, animation, 1)
    }

    #[must_use]
    pub fn play_loop(armature: Entity, animation: impl Into<String>) -> Self {
        Self::play_times(armature, animation, 0)
    }

    /// Plays `animation` with its authored play count.
    #[must_use]
    pub fn play(armature: Entity, animation: impl Into<String>) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Play {
                animation: Some(animation.into()),
                play_times: -1,
            },
        }
    }

    /// Plays with explicit play count (negative inherits, zero loops forever).
    #[must_use]
    pub fn play_times(armature: Entity, animation: impl Into<String>, play_times: i32) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Play {
                animation: Some(animation.into()),
                play_times,
            },
        }
    }

    /// Plays with fade/seek/speed options.
    #[must_use]
    pub fn play_config(armature: Entity, config: DragonBonesPlayConfig) -> Self {
        Self {
            armature,
            action: DragonBonesAction::PlayConfig(config),
        }
    }

    #[must_use]
    pub fn stop(armature: Entity) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Stop,
        }
    }

    #[must_use]
    pub fn pause(armature: Entity) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Pause,
        }
    }

    #[must_use]
    pub fn resume(armature: Entity) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Resume,
        }
    }

    /// Sets the playback speed (`1.0` = normal).
    #[must_use]
    pub fn set_speed(armature: Entity, speed: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetSpeed(speed),
        }
    }

    /// Seeks the current animation to `position` seconds without restarting it.
    #[must_use]
    pub fn seek(armature: Entity, position: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Seek { position },
        }
    }

    /// Seeks the current animation to `fraction` (0..=1) of its duration.
    #[must_use]
    pub fn seek_progress(armature: Entity, fraction: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SeekProgress { fraction },
        }
    }

    /// Sets the play count of the active states (negative inherits, zero loops forever).
    #[must_use]
    pub fn set_loop(armature: Entity, play_times: i32) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetLoop { play_times },
        }
    }

    /// Sets the animation layer of the active states.
    #[must_use]
    pub fn set_layer(armature: Entity, layer: i32) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetLayer { layer },
        }
    }

    /// Sets the animation group of the active states.
    #[must_use]
    pub fn set_group(armature: Entity, group: impl Into<String>) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetGroup {
                group: group.into(),
            },
        }
    }

    /// Fades in `animation` over `duration` seconds.
    #[must_use]
    pub fn fade_in(armature: Entity, animation: impl Into<String>, duration: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::FadeIn {
                animation: animation.into(),
                duration,
            },
        }
    }

    /// Fades out every active state over `duration` seconds.
    #[must_use]
    pub fn fade_out(armature: Entity, duration: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::FadeOut { duration },
        }
    }

    /// Sets one slot's color multiplier/offset.
    #[must_use]
    pub fn set_slot_tint(armature: Entity, slot: impl Into<String>, color: ColorTransform) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetSlotTint {
                slot: slot.into(),
                color,
            },
        }
    }

    /// Shows or hides one slot.
    #[must_use]
    pub fn set_slot_visible(armature: Entity, slot: impl Into<String>, visible: bool) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetSlotVisible {
                slot: slot.into(),
                visible,
            },
        }
    }

    /// Sets the armature-wide alpha multiplier.
    #[must_use]
    pub fn set_armature_alpha(armature: Entity, alpha: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetArmatureAlpha(alpha),
        }
    }

    /// Flips the armature horizontally and/or vertically.
    #[must_use]
    pub fn set_flip(armature: Entity, flip_x: Option<bool>, flip_y: Option<bool>) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetFlip { flip_x, flip_y },
        }
    }

    /// Apply a state-level control. Other states keep their settings.
    #[must_use]
    pub fn control(
        armature: Entity,
        target: impl Into<DragonBonesTarget>,
        action: DragonBonesStateAction,
    ) -> Self {
        Self {
            armature,
            action: DragonBonesAction::Control {
                target: target.into(),
                action,
            },
        }
    }

    #[must_use]
    pub fn seek_state(armature: Entity, state: DragonBonesStateId, seconds: f64) -> Self {
        Self::control(armature, state, DragonBonesStateAction::Seek(seconds))
    }

    #[must_use]
    pub fn set_speed_for(
        armature: Entity,
        target: impl Into<DragonBonesTarget>,
        speed: f64,
    ) -> Self {
        Self::control(armature, target, DragonBonesStateAction::SetSpeed(speed))
    }

    #[must_use]
    pub fn set_weight(armature: Entity, target: impl Into<DragonBonesTarget>, weight: f64) -> Self {
        Self::control(armature, target, DragonBonesStateAction::SetWeight(weight))
    }

    #[must_use]
    pub fn fade_out_for(
        armature: Entity,
        target: impl Into<DragonBonesTarget>,
        duration: f64,
    ) -> Self {
        Self::control(armature, target, DragonBonesStateAction::FadeOut(duration))
    }

    #[must_use]
    pub fn add_bone_mask(
        armature: Entity,
        target: impl Into<DragonBonesTarget>,
        bone: impl Into<String>,
        recursive: bool,
    ) -> Self {
        Self::control(
            armature,
            target,
            DragonBonesStateAction::AddBoneMask {
                bone: bone.into(),
                recursive,
            },
        )
    }

    #[must_use]
    pub fn remove_bone_mask(
        armature: Entity,
        target: impl Into<DragonBonesTarget>,
        bone: impl Into<String>,
        recursive: bool,
    ) -> Self {
        Self::control(
            armature,
            target,
            DragonBonesStateAction::RemoveBoneMask {
                bone: bone.into(),
                recursive,
            },
        )
    }

    #[must_use]
    pub fn clear_bone_mask(armature: Entity, target: impl Into<DragonBonesTarget>) -> Self {
        Self::control(armature, target, DragonBonesStateAction::ClearBoneMask)
    }

    /// Core's first positive rate is retained and inherited by children and
    /// future matching builds. Query [`crate::DragonBonesAnimationStatus`] for
    /// the actual rate and whether a pose cache is currently in use.
    #[must_use]
    pub fn set_cache_frame_rate(armature: Entity, rate: f64) -> Self {
        Self {
            armature,
            action: DragonBonesAction::SetCacheFrameRate(rate),
        }
    }

    /// Replaces one atlas page for *every* instance sharing the same primary
    /// atlas registration, including child armatures. Use skin or display
    /// replacement for a per-character change.
    #[must_use]
    pub fn replace_atlas(armature: Entity, page: usize, atlas: Handle<AtlasAsset>) -> Self {
        Self {
            armature,
            action: DragonBonesAction::ReplaceAtlas { page, atlas },
        }
    }

    /// Replaces the armature's skin with a skin from another skeleton/data.
    ///
    /// `source_armature` is the armature name in the source skeleton that owns
    /// `skin`. The source atlas handles must cover every texture used by that
    /// skin; they are registered under a per-command atlas key and stay alive
    /// with the target armature.
    #[must_use]
    pub fn replace_skin_from(
        armature: Entity,
        source_armature: impl Into<String>,
        skin: impl Into<String>,
        skeleton: Handle<SkeletonAsset>,
        atlases: Vec<Handle<AtlasAsset>>,
    ) -> Self {
        Self {
            armature,
            action: DragonBonesAction::ReplaceSkinFrom {
                source_armature: source_armature.into(),
                skin: skin.into(),
                skeleton,
                atlases,
            },
        }
    }

    /// Replaces the armature's skin with `skin` from the same skeleton data.
    /// Each replaced slot drops earlier named display overrides.
    #[must_use]
    pub fn replace_skin(armature: Entity, skin: impl Into<String>) -> Self {
        Self {
            armature,
            action: DragonBonesAction::ReplaceSkin { skin: skin.into() },
        }
    }

    /// Select a named display from the default skin. Replacing a child
    /// armature or creating one this way is unsupported.
    #[must_use]
    pub fn replace_display(
        armature: Entity,
        slot: impl Into<String>,
        display: impl Into<String>,
    ) -> Self {
        Self {
            armature,
            action: DragonBonesAction::ReplaceDisplay {
                slot: slot.into(),
                display: Some(display.into()),
            },
        }
    }

    /// Clears `slot`'s current display. Hide a child armature with
    /// [`Self::set_slot_visible`] to keep its live binding intact.
    #[must_use]
    pub fn clear_display(armature: Entity, slot: impl Into<String>) -> Self {
        Self {
            armature,
            action: DragonBonesAction::ReplaceDisplay {
                slot: slot.into(),
                display: None,
            },
        }
    }
}

/// Machine-readable categories for command failures. See also the human-readable
/// diagnostic on [`DragonBonesCommandError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DragonBonesCommandErrorKind {
    EntityNotFound,
    NotArmature,
    NotReady,
    BuildFailed,
    StaleInstance,
    AnimationNotFound,
    NoActiveState,
    StateNotFound,
    BoneNotFound,
    SlotNotFound,
    DisplayNotFound,
    UnsupportedDisplay,
    SkinNotFound,
    UnsupportedSkin,
    AssetNotLoaded,
    AtlasPageNotFound,
    TextureNotFound,
    InvalidParameter,
    CacheRateLocked,
}

/// Reported when a [`DragonBonesCommand`] cannot be applied.
///
/// Commands are fire-and-forget messages, so failures (entity without an
/// armature, armature already disposed, non-existent animation name) are
/// reported through this message instead of being swallowed by `warn!`.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct DragonBonesCommandError {
    /// Entity the command targeted.
    pub armature: Entity,
    pub kind: DragonBonesCommandErrorKind,
    /// Human-readable reason.
    pub message: String,
}
