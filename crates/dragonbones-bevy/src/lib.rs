//! Bevy adapter for `dragonbones-core`.
//!
//! This crate follows the "B2" path from
//! `docs/design/bevy_skew_transform.md`: core computes each slot's
//! `global_transform_matrix`; the adapter writes that affine matrix directly
//! into Bevy's `GlobalTransform` in `PostUpdate`, after Bevy's transform
//! propagation and before visibility/rendering consume it. No vertex baking is
//! needed for the transform itself, and skew is preserved exactly.
//!
//! Slots are drawn with the adapter's own [`DragonBonesMaterial`], a custom
//! `Material2d` shared per `(atlas page image, blend mode)`. It supports the
//! fixed-function DragonBones blend modes ([`DragonBonesBlend`]: Normal, Add,
//! Multiply, Screen); modes that need render-target reads (Overlay, …) fall back
//! to Normal for now.
//!
//! # Starting a character
//!
//! ```no_run
//! use bevy::prelude::*;
//! use dragonbones_bevy::prelude::*;
//!
//! fn main() {
//!     App::new()
//!         .add_plugins((DefaultPlugins, DragonBonesPlugin))
//!         .add_systems(Startup, setup)
//!         .add_systems(Update, on_ready
//!             .after(DragonBonesSystems::Setup)
//!             .before(DragonBonesSystems::Advance))
//!         .add_systems(Update, observe.after(DragonBonesSystems::Advance))
//!         .run();
//! }
//!
//! fn setup(mut commands: Commands, assets: Res<AssetServer>) {
//!     commands.spawn(Camera2d);
//!     commands.spawn((
//!         DragonBonesArmature::new(
//!             assets.load("Dragon/Dragon_ske.json"),
//!             assets.load("Dragon/Dragon_tex.json"),
//!             "Dragon",
//!         ).with_animation("stand"),
//!         Transform::from_scale(Vec3::new(1., -1., 1.)),
//!     ));
//! }
//!
//! fn on_ready(
//!     mut ready: MessageReader<DragonBonesReadyEvent>,
//!     mut commands: MessageWriter<DragonBonesCommand>,
//! ) {
//!     for rig in ready.read() {
//!         commands.write(DragonBonesCommand::play_loop(rig.entity, "walk"));
//!     }
//! }
//!
//! fn observe(
//!     mut events: MessageReader<DragonBonesEvent>,
//!     actors: Query<&DragonBonesAnimationStatus>,
//! ) {
//!     for event in events.read() {
//!         if let Ok(status) = actors.get(event.entity)
//!             && let Some(state) = event.state_id.and_then(|id| status.state(id))
//!         {
//!             info!("{:?} {} at {:.0}%", event.root_entity, state.animation, state.progress() * 100.);
//!         }
//!     }
//! }
//! ```
//!
//! [`DragonBonesReadyEvent`] means an instance can accept commands.
//! Check [`DragonBonesTextureStatus`] for its page images. Handle failures
//! via [`DragonBonesLoadFailedEvent`] and [`DragonBonesCommandError`].
//! Read [`DragonBonesQuery`] after [`DragonBonesSystems::SyncTransforms`]
//! in PostUpdate. Wait until [`DragonBonesSystems::SyncAttachments`] for
//! attached entities. Despawn the request entity to release the armature.

mod asset;
mod blend;
mod commands;
mod debug;
mod events;
mod hash;
mod image_pool;
mod loading;
mod material;
mod math;
mod player;
mod render;
mod runtime;
mod spatial;
mod status;
mod sync;

// Keep the standalone examples usable without a direct dragonbones-core import.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
mod readme {}

pub use asset::{
    AtlasAsset, AtlasAssetLoader, DragonBonesAssetError, SkeletonAsset, SkeletonAssetLoader,
};
pub use blend::DragonBonesBlend;
pub use debug::{DragonBonesDebugConfig, DragonBonesDebugPlugin};
pub use dragonbones_core::core::enums::AnimationFadeOutMode as DragonBonesFadeOutMode;
pub use dragonbones_core::event::EventObject as DragonBonesEventObject;
pub use dragonbones_core::geom::ColorTransform;
pub use events::DragonBonesEvent;
pub use loading::{
    DragonBonesLoadErrorKind, DragonBonesLoadFailedEvent, DragonBonesReadyEvent, DragonBonesRetry,
    DragonBonesTexturePage, DragonBonesTextureState, DragonBonesTextureStatus,
};
pub use material::DragonBonesMaterial;
pub use math::{matrix_to_affine3a, slot_z};
pub use player::{
    DragonBonesAction, DragonBonesCommand, DragonBonesCommandError, DragonBonesCommandErrorKind,
    DragonBonesPlayConfig, DragonBonesStateAction, DragonBonesTarget,
};
pub use render::{DragonBonesSlotVisual, SlotRenderKind};
pub use runtime::{
    DragonBonesArmature, DragonBonesArmaturePhase, DragonBonesArmatureState,
    DragonBonesAttachmentStatus, DragonBonesBoneAttachment, DragonBonesChildArmature,
    DragonBonesExtraAtlases, DragonBonesInstance, DragonBonesPlaybackState, DragonBonesPlugin,
    DragonBonesRuntime, DragonBonesSlot, DragonBonesSorting, DragonBonesSyncConfig,
    DragonBonesSystems,
};
pub use spatial::{DragonBonesHit, DragonBonesQuery, DragonBonesQueryError, DragonBonesSlotInfo};
pub use status::{DragonBonesAnimationStatus, DragonBonesStateId, DragonBonesStateStatus};

pub mod prelude {
    pub use crate::{
        AtlasAsset, ColorTransform, DragonBonesAction, DragonBonesAnimationStatus,
        DragonBonesArmature, DragonBonesArmaturePhase, DragonBonesArmatureState,
        DragonBonesAssetError, DragonBonesAttachmentStatus, DragonBonesBlend,
        DragonBonesBoneAttachment, DragonBonesChildArmature, DragonBonesCommand,
        DragonBonesCommandError, DragonBonesCommandErrorKind, DragonBonesDebugConfig,
        DragonBonesDebugPlugin, DragonBonesEvent, DragonBonesEventObject, DragonBonesExtraAtlases,
        DragonBonesFadeOutMode, DragonBonesHit, DragonBonesInstance, DragonBonesLoadErrorKind,
        DragonBonesLoadFailedEvent, DragonBonesMaterial, DragonBonesPlayConfig,
        DragonBonesPlaybackState, DragonBonesPlugin, DragonBonesQuery, DragonBonesQueryError,
        DragonBonesReadyEvent, DragonBonesRetry, DragonBonesRuntime, DragonBonesSlot,
        DragonBonesSlotInfo, DragonBonesSlotVisual, DragonBonesSorting, DragonBonesStateAction,
        DragonBonesStateId, DragonBonesStateStatus, DragonBonesSyncConfig, DragonBonesSystems,
        DragonBonesTarget, DragonBonesTexturePage, DragonBonesTextureState,
        DragonBonesTextureStatus, SkeletonAsset, SlotRenderKind,
    };
}
