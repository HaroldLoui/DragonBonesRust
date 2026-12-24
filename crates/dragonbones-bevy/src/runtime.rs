use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::asset::AssetApp;
use bevy::camera::visibility::VisibilitySystems;
use bevy::ecs::entity::EntityHashMap;
use bevy::ecs::system::SystemParam;
use bevy::math::Affine3A;
use bevy::platform::collections::HashMap as BevyHashMap;
use bevy::prelude::*;
use bevy::sprite_render::Material2dPlugin;
use bevy::transform::TransformSystems;
use dragonbones_core::animation::StateId;
use dragonbones_core::armature::{Armature, ArmatureIdx, DisplayHandle, SlotIdx};
use dragonbones_core::factory::BaseFactory;

use crate::DragonBonesAnimationStatus;
use crate::asset::{AtlasAsset, AtlasAssetLoader, SkeletonAsset, SkeletonAssetLoader};
use crate::blend::DragonBonesBlend;
use crate::commands::apply_dragonbones_commands;
use crate::events::{BevyArmatureProxy, DragonBonesEvent, DragonBonesEventQueue};
use crate::image_pool::ImageMeshPool;
use crate::loading::{
    BuildAssets, BuildError, DragonBonesLoadErrorKind, DragonBonesLoadFailedEvent,
    DragonBonesReadyEvent, DragonBonesRetry, DragonBonesTextureStatus, ResolvedAssets,
};
use crate::material::{self, DragonBonesMaterial, DragonBonesMaterials, MaterialKey};
use crate::math::matrix_to_affine3a;
use crate::player::DragonBonesCommand;
use crate::render;
use crate::sync;

type AtlasPages = Arc<[(Handle<Image>, UVec2)]>;

/// The page list and Core's texture metadata have the same lifetime. A new
/// instance must see replacements made by earlier users of this registration.
pub(crate) struct AtlasRegistration {
    users: usize,
    pub(crate) pages: AtlasPages,
}

type ArmatureBindings = BevyHashMap<ArmatureIdx, ArmatureBinding>;

/// Non-send runtime state. `BaseFactory` contains trait objects
/// (`Box<dyn ArmatureProxy>`, `Box<dyn EventDispatcher>`) without `Send` bounds,
/// so it is stored as a Bevy non-send resource and only touched from the main
/// thread.
#[derive(Default)]
pub struct DragonBonesRuntime {
    /// Advanced access. Do not build or dispose adapter-owned instances here.
    /// Use commands, entity despawn and the read-only status component in games.
    pub factory: BaseFactory,
    /// Share identical image quads on subsequent builds, including child armatures.
    /// Defaults to false. Existing slots retain their ownership until a tint or
    /// display write or despawn. Keep this off if game code edits mesh assets directly.
    pub share_image_meshes: bool,
    /// Adapter bookkeeping for every built armature, used to release core and
    /// GPU state when the root entity is despawned.
    pub(crate) bindings: ArmatureBindings,
    /// `factory.data_map` / `factory.atlas_map` reference counts. The adapter
    /// registers one entry per unique asset handle; the entry is removed with
    /// the last armature that used it.
    data_refs: HashMap<String, usize>,
    pub(crate) atlas_refs: HashMap<String, AtlasRegistration>,
}

/// What the adapter owns on behalf of one armature instance.
pub(crate) struct ArmatureBinding {
    pub(crate) instance_id: u64,
    pub(crate) textures_dirty: bool,
    /// Per-state speed overrides survive an armature-wide pause.
    pub(crate) state_speeds: Vec<(StateId, f64)>,
    pub(crate) root: Entity,
    /// Stable SlotIdx order, independent of the public draw-order list.
    pub(crate) slots: Vec<(Entity, Handle<Mesh>)>,
    /// Every `(atlas image, blend mode)` material key this armature acquired,
    /// deduplicated. Cleanup releases exactly these keys, so the shared material
    /// cache's reference counts stay balanced even when slots change blend mode
    /// at runtime (the old key is kept until the armature is disposed, which
    /// bounds the set to at most four keys per atlas page).
    pub(crate) materials: HashSet<MaterialKey>,
    pub(crate) dragon_bones_key: String,
    pub(crate) atlas_key: String,
    /// Atlas pages per factory atlas key. The primary build key maps to the
    /// pages passed to `spawn_armature_slots`; cross-data skin replacement adds
    /// further keys here.
    pub(crate) atlas_sets: HashMap<String, AtlasPages>,
    /// Extra `(data, atlas)` registrations made by cross-data skin replacement;
    /// released with the armature.
    pub(crate) extra_registrations: Vec<(String, String)>,
    /// Per-slot materials created for non-zero color offsets (not shared, so
    /// they are not in `materials`).
    pub(crate) dynamic_materials: Vec<Handle<DragonBonesMaterial>>,
    /// Root affine written by the last sync, used for the armature-level dirty
    /// check.
    pub(crate) last_root: Option<Affine3A>,
    /// Pose hash of the last sync, used for the armature-level dirty check.
    pub(crate) last_pose: Option<u64>,
    /// Parent armature when this binding belongs to a child-armature display.
    pub(crate) parent: Option<ArmatureIdx>,
    /// Effective visibility written by the last sync: toggling the root's
    /// `Visibility` has to resync the slots so concrete inherited/hidden values
    /// stay in sync with the pose.
    pub(crate) last_visible: Option<bool>,
}

impl ArmatureBinding {
    // Core resolves an initial clip's authored scale before the adapter sees
    // the state. Preserve it just like a targeted override on pause/resume.
    fn initial_speeds(arm: &Armature) -> Vec<(StateId, f64)> {
        arm.animation
            .states()
            .filter_map(|(id, s)| (s.time_scale != 1.0).then_some((id, s.time_scale)))
            .collect()
    }

    pub(crate) fn desired_speed(&self, id: StateId, default: f64) -> f64 {
        self.state_speeds
            .iter()
            .find(|(key, _)| *key == id)
            .map_or(default, |(_, speed)| *speed)
    }
}

/// Adapter-level playback state for one armature root.
///
/// Core animation states each carry their own `time_scale` (matching the
/// reference runtime); this component remembers the *desired* armature speed and
/// whether the armature is paused so a subsequent `Play` inherits them.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct DragonBonesPlaybackState {
    /// Desired playback speed (`1.0` = authored speed).
    pub time_scale: f64,
    /// Whether commands should keep newly started animations frozen.
    pub paused: bool,
}

impl Default for DragonBonesPlaybackState {
    fn default() -> Self {
        Self {
            time_scale: 1.0,
            paused: false,
        }
    }
}

/// Optional extra atlases for a skeleton whose textures span multiple
/// `_tex.json` files. The primary [`DragonBonesArmature::atlas`] stays required;
/// extras are registered under the same factory cache key, in this order, and
/// their page index matches the core [`dragonbones_core::model::TextureAtlasRef`].
#[derive(Component, Clone, Debug, Default)]
pub struct DragonBonesExtraAtlases(pub Vec<Handle<AtlasAsset>>);

/// Marks the root entity spawned for a child-armature display.
///
/// Child armatures are built by core when a slot's display is an armature; the
/// adapter spawns a nested root entity under the owning slot entity and drives
/// its slots through the same sync path. The child armature's world transform is
/// the owning slot's world transform.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragonBonesChildArmature {
    /// Slot entity of the parent armature whose display is this armature.
    pub parent_slot: Entity,
    /// Core armature instance of the parent.
    pub parent: ArmatureIdx,
}

/// Attaches an entity to a bone without spawning bone ECS entities.
///
/// Spawn the attachment as a **root** entity (no `ChildOf`) with this component
/// and a `GlobalTransform`; `sync_bone_attachments` writes
/// `root_world * bone_world * offset` after the normal slot sync. Keeping the
/// attachment out of Bevy's transform hierarchy avoids propagation overwriting
/// the affine written by the adapter.
#[derive(Component, Clone, Debug)]
#[require(GlobalTransform, DragonBonesAttachmentStatus)]
pub struct DragonBonesBoneAttachment {
    /// Armature root entity (carries [`DragonBonesInstance`]).
    pub root: Entity,
    /// Bone name in the armature data.
    pub bone: String,
    /// Local offset applied after the bone's world matrix.
    pub offset: Transform,
}

/// Updated by [`DragonBonesSystems::SyncAttachments`]. When the target is
/// unavailable the adapter leaves the attachment alive and stops writing its
/// transform. Gameplay can hide, retarget or despawn the entity.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DragonBonesAttachmentStatus {
    #[default]
    MissingRoot,
    MissingBone,
    Attached,
}

/// Tuning knobs for the adapter's per-frame slot sync.
///
/// [`DragonBonesPlugin`] preserves an existing resource. Changes made at
/// runtime take effect on the next [`DragonBonesSystems::SyncTransforms`].
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragonBonesSyncConfig {
    /// Skip slot updates when the pose, effective root transform and visibility
    /// are unchanged and propagation has left the slot transforms intact.
    /// A root-only change restores world transforms and visibility without
    /// rewriting the pose's geometry or materials.
    /// Set to `false` to update every slot without hashing. Re-enabling this
    /// option starts with one full sync.
    pub skip_clean_armatures: bool,
}

impl Default for DragonBonesSyncConfig {
    fn default() -> Self {
        Self {
            skip_clean_armatures: true,
        }
    }
}

/// Cross-armature draw-order aid.
///
/// For roots at equal depth, use a step larger than the greatest accumulated
/// slot depth in any tree. Each slot adds `draw_rank * 0.001` to its effective
/// root z. A child root inherits the depth of its parent slot.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct DragonBonesSorting {
    /// Extra z per top-level armature index. This leaves the game root's
    /// transform untouched. Defaults to `0.0`.
    pub armature_z_step: f32,
}

impl Default for DragonBonesSorting {
    fn default() -> Self {
        Self {
            armature_z_step: 0.0,
        }
    }
}

impl DragonBonesRuntime {
    /// Splits the runtime into the core factory and the adapter bindings so the
    /// sync system can hold an immutable factory borrow and a mutable bindings
    /// borrow at the same time.
    pub(crate) fn split_mut(&mut self) -> (&BaseFactory, &mut ArmatureBindings) {
        (&self.factory, &mut self.bindings)
    }

    /// Number of armatures (including child-armature displays) currently tracked
    /// by the adapter. Mostly useful for diagnostics and tests.
    #[must_use]
    pub fn bound_armature_count(&self) -> usize {
        self.bindings.len()
    }

    /// Immutable view of a built armature, for debug overlays and preview tools.
    ///
    /// The adapter normally owns the factory internally; this accessor exposes
    /// the read-only armature state (bones, slots, animation states) without
    /// letting callers mutate it. Prefer the `DragonBonesCommand` path for
    /// playback control.
    #[must_use]
    pub fn armature(&self, idx: ArmatureIdx) -> Option<&Armature> {
        self.factory
            .armatures
            .get(idx.index())
            .and_then(Option::as_ref)
    }

    /// Read-only world transform of a named bone (armature space; the caller's
    /// armature-root transform is not applied). This is the low-cost C2 path for
    /// games that want to move their own effects every frame.
    #[must_use]
    pub fn bone_transform(&self, idx: ArmatureIdx, bone_name: &str) -> Option<Affine3A> {
        let armature = self.armature(idx)?;
        let bone_idx = armature.get_bone(bone_name)?;
        let bone = armature.bones.get(bone_idx.index())?;
        Some(matrix_to_affine3a(&bone.base.global_transform_matrix, 0.0))
    }

    pub(crate) fn register_atlas(&mut self, key: &str, atlases: &[&AtlasAsset]) -> AtlasPages {
        let registration = self.atlas_refs.entry(key.to_owned()).or_insert_with(|| {
            self.factory.atlas_map.insert(
                key.to_owned(),
                atlases.iter().map(|page| page.data.clone()).collect(),
            );
            AtlasRegistration {
                users: 0,
                pages: atlases.iter().map(|page| page.page()).collect(),
            }
        });
        Arc::clone(&registration.pages)
    }

    pub(crate) fn retain_data(&mut self, dragon_bones_key: &str, atlas_key: &str) {
        *self
            .data_refs
            .entry(dragon_bones_key.to_owned())
            .or_insert(0) += 1;
        self.atlas_refs
            .get_mut(atlas_key)
            .expect("registered atlas")
            .users += 1;
    }

    /// Removes registrations made for a build that failed before any armature
    /// bound them, without touching refcounts owned by live armatures.
    pub(crate) fn drop_unretained_registration(&mut self, dragon_bones_key: &str, atlas_key: &str) {
        if self.data_refs.get(dragon_bones_key).copied().unwrap_or(0) == 0 {
            let _ = self.factory.data_map.shift_remove(dragon_bones_key);
        }
        if self
            .atlas_refs
            .get(atlas_key)
            .is_some_and(|registration| registration.users == 0)
        {
            self.atlas_refs.remove(atlas_key);
            let _ = self.factory.atlas_map.shift_remove(atlas_key);
        }
    }

    fn release_data(&mut self, dragon_bones_key: &str, atlas_key: &str) {
        if let Some(count) = self.data_refs.get_mut(dragon_bones_key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.data_refs.remove(dragon_bones_key);
                let _ = self.factory.data_map.shift_remove(dragon_bones_key);
            }
        }
        if let Some(registration) = self.atlas_refs.get_mut(atlas_key) {
            registration.users -= 1;
            if registration.users == 0 {
                self.atlas_refs.remove(atlas_key);
                let _ = self.factory.atlas_map.shift_remove(atlas_key);
            }
        }
    }
}

/// Request an armature on an entity. The entity is the armature root; its
/// `Transform` is the armature's world transform (apply the y-down flip here
/// once, e.g. `scale = (1, -1, 1)`).
#[derive(Component, Clone)]
#[require(Transform, Visibility)]
pub struct DragonBonesArmature {
    pub skeleton: Handle<SkeletonAsset>,
    pub atlas: Handle<AtlasAsset>,
    pub armature_name: String,
    /// Animation to play when the armature is built. `None` plays the data's
    /// default animation, if any.
    pub animation: Option<String>,
}

impl DragonBonesArmature {
    /// Build a request that plays the authored default, or displays a static rig.
    #[must_use]
    pub fn new(
        skeleton: Handle<SkeletonAsset>,
        atlas: Handle<AtlasAsset>,
        armature_name: impl Into<String>,
    ) -> Self {
        Self {
            skeleton,
            atlas,
            armature_name: armature_name.into(),
            animation: None,
        }
    }

    /// Require a named clip at build time. A missing clip fails the request
    /// with [`DragonBonesLoadErrorKind::AnimationNotFound`].
    #[must_use]
    pub fn with_animation(mut self, name: impl Into<String>) -> Self {
        self.animation = Some(name.into());
        self
    }
}

/// Build state of a [`DragonBonesArmature`] request.
///
/// The request is a one-shot build descriptor: the adapter builds the armature
/// when both assets are loaded and then treats the component as immutable.
/// Changing fields afterwards is ignored (warned once per distinct request); use
/// [`crate::DragonBonesCommand`] to switch animations at runtime.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct DragonBonesArmatureState {
    pub phase: DragonBonesArmaturePhase,
    /// Fingerprint of the request fields the state was last synced with.
    pub request_hash: u64,
}

/// Phase of a [`DragonBonesArmature`] request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragonBonesArmaturePhase {
    /// The skeleton/atlas assets are still loading.
    WaitingForAssets,
    /// The armature was built and is driven by the adapter.
    Ready,
    /// Building failed (e.g. the armature name does not exist in the skeleton).
    Failed {
        /// Human-readable reason.
        message: String,
    },
}

fn request_hash(request: &DragonBonesArmature, extras: Option<&DragonBonesExtraAtlases>) -> u64 {
    const SEED: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = SEED;
    let mut mix = |value: u64| {
        hash = (hash ^ value).wrapping_mul(PRIME);
    };
    for byte in request.armature_name.as_bytes() {
        mix(u64::from(*byte));
    }
    match &request.animation {
        Some(animation) => {
            mix(1);
            for byte in animation.as_bytes() {
                mix(u64::from(*byte));
            }
        }
        None => mix(0),
    }
    mix_asset_id(&mut mix, request.skeleton.id());
    mix_asset_id(&mut mix, request.atlas.id());
    if let Some(extras) = extras {
        for page in &extras.0 {
            mix_asset_id(&mut mix, page.id());
        }
    }
    hash
}

fn mix_asset_id<A: bevy::asset::Asset>(mix: &mut impl FnMut(u64), id: bevy::asset::AssetId<A>) {
    match id.untyped() {
        bevy::asset::UntypedAssetId::Index { index, .. } => {
            mix(0);
            mix(index.to_bits());
        }
        bevy::asset::UntypedAssetId::Uuid { uuid, .. } => {
            mix(1);
            let bits = uuid.as_u128();
            mix(bits as u64);
            mix((bits >> 64) as u64);
        }
    }
}

/// Runtime binding between an armature root entity and the core arena.
#[derive(Component)]
pub struct DragonBonesInstance {
    pub armature: ArmatureIdx,
    /// Entities in the draw order at assembly time. Use
    /// [`crate::DragonBonesQuery::slot_entity`] for stable lookup by name.
    pub slots: Vec<Entity>,
}

/// Marks a spawned slot entity and identifies its core slot identity.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragonBonesSlot {
    pub armature: ArmatureIdx,
    pub slot: SlotIdx,
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum DragonBonesSystems {
    /// Release armatures whose root entity disappeared before building new ones.
    Cleanup,
    /// Assemble requests and send [`DragonBonesReadyEvent`] in Update.
    Setup,
    /// Apply commands, advance Core, refresh snapshots and forward events in Update.
    Advance,
    /// Publish world-space transforms in PostUpdate after Bevy propagation.
    SyncTransforms,
    /// Read attachment GlobalTransforms after this set in PostUpdate.
    SyncAttachments,
}

/// Bevy plugin for the DragonBones adapter.
pub struct DragonBonesPlugin;

impl Plugin for DragonBonesPlugin {
    fn build(&self, app: &mut App) {
        // The custom material's fragment shader is embedded in this crate;
        // register it before adding the material plugin so the shader asset is
        // available when the first pipeline is specialized.
        material::register(app);

        // Child armatures share the root's event queue so their lifecycle and
        // frame events reach the same Bevy message stream.
        let event_queue = DragonBonesEventQueue::default();
        let mut runtime = DragonBonesRuntime::default();
        {
            let child_queue = event_queue.clone();
            runtime
                .factory
                .set_proxy_factory(move || Box::new(BevyArmatureProxy::new(child_queue.clone())));
        }

        // Slot visibility is written as inherited/hidden, so the adapter relies
        // on Bevy's hierarchy propagation; the mesh asset collection is also
        // registered here so headless/adapter-only apps can spawn slots.
        // Slot meshes are part of the adapter's output, so the asset type is
        // registered here too (asset-only/headless apps do not necessarily add
        // the render plugins that normally do this).
        app.init_asset::<Mesh>()
            .init_asset::<SkeletonAsset>()
            .init_asset::<AtlasAsset>()
            .add_plugins(Material2dPlugin::<DragonBonesMaterial>::default())
            .register_asset_loader(SkeletonAssetLoader)
            .register_asset_loader(AtlasAssetLoader)
            .init_resource::<DragonBonesMaterials>()
            .init_resource::<ImageMeshPool>()
            .init_resource::<DragonBonesSyncConfig>()
            .init_resource::<DragonBonesSorting>()
            .insert_non_send(event_queue)
            .add_message::<DragonBonesEvent>()
            .add_message::<DragonBonesReadyEvent>()
            .add_message::<DragonBonesLoadFailedEvent>()
            .add_message::<DragonBonesCommand>()
            .add_message::<crate::player::DragonBonesCommandError>()
            .insert_non_send(runtime)
            .configure_sets(
                Update,
                (
                    DragonBonesSystems::Cleanup,
                    DragonBonesSystems::Setup,
                    DragonBonesSystems::Advance,
                )
                    .chain(),
            )
            .configure_sets(
                PostUpdate,
                DragonBonesSystems::SyncTransforms
                    .after(TransformSystems::Propagate)
                    // Mesh changes must reach bounds and retained Transparent2d
                    // sort keys before Bevy checks material specialization.
                    .before(bevy::asset::AssetEventSystems)
                    .before(VisibilitySystems::VisibilityPropagate)
                    .before(VisibilitySystems::CalculateBounds)
                    .before(VisibilitySystems::UpdateFrusta)
                    .before(VisibilitySystems::CheckVisibility),
            )
            .add_systems(
                Update,
                (
                    cleanup_armatures.in_set(DragonBonesSystems::Cleanup),
                    setup_armatures.in_set(DragonBonesSystems::Setup),
                    (
                        // Commands take effect before this frame's advance, and the
                        // events buffered by the advance must be readable in the
                        // same frame.
                        apply_dragonbones_commands,
                        advance_dragonbones,
                        crate::status::sync_status,
                        crate::loading::sync_textures,
                        crate::events::forward_dragonbones_events,
                    )
                        .chain()
                        .in_set(DragonBonesSystems::Advance),
                ),
            )
            .add_systems(
                PostUpdate,
                sync::sync_dragonbones.in_set(DragonBonesSystems::SyncTransforms),
            )
            .add_systems(
                PostUpdate,
                sync::sync_bone_attachments
                    .in_set(DragonBonesSystems::SyncAttachments)
                    .after(DragonBonesSystems::SyncTransforms)
                    .before(VisibilitySystems::VisibilityPropagate),
            );
    }
}

/// Built only on frames with a burst of removal notifications. The live
/// bindings remain authoritative when both a parent and a child are removed.
struct RemovalIndex {
    roots: EntityHashMap<ArmatureIdx>,
    children: BevyHashMap<ArmatureIdx, Vec<ArmatureIdx>>,
}

impl RemovalIndex {
    fn new(bindings: &ArmatureBindings) -> Self {
        let mut roots = EntityHashMap::with_capacity(bindings.len());
        let mut children = BevyHashMap::<_, Vec<_>>::default();
        for (&id, binding) in bindings {
            roots.insert(binding.root, id);
            if let Some(parent) = binding.parent {
                children.entry(parent).or_default().push(id);
            }
        }
        Self { roots, children }
    }
}

/// Releases the core armature tree, its meshes and its shared atlas materials
/// when a root entity (or at least its [`DragonBonesInstance`]) disappears.
///
/// Core `dispose_armature` only queues the disposal (`Armature.dispose()` in the
/// reference implementation buffers the object); the real `on_clear` runs in the
/// next `advance_time`, which happens later in this same `Update` because
/// [`DragonBonesSystems::Cleanup`] is ordered before
/// [`DragonBonesSystems::Advance`]. Child armatures are disposed by core's own
/// recursive BFS, so the adapter only releases their GPU assets and entities.
#[allow(clippy::too_many_arguments)]
fn cleanup_armatures(
    mut commands: Commands,
    mut removed: RemovedComponents<DragonBonesInstance>,
    event_queue: NonSend<DragonBonesEventQueue>,
    mut runtime: NonSendMut<DragonBonesRuntime>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<DragonBonesMaterial>>,
    mut material_cache: ResMut<DragonBonesMaterials>,
    mut image_pool: ResMut<ImageMeshPool>,
) {
    // One parent/child pair can emit two notifications. For sparse removals
    // a few linear scans cost less than indexing the whole scene.
    const MIN_REMOVAL_EVENTS_FOR_INDEX: usize = 8;
    let index = (removed.len() >= MIN_REMOVAL_EVENTS_FOR_INDEX)
        .then(|| RemovalIndex::new(&runtime.bindings));
    let mut stack = Vec::new();
    for entity in removed.read() {
        let root = match &index {
            Some(index) => index.roots.get(&entity).copied(),
            None => runtime
                .bindings
                .iter()
                .find_map(|(&id, b)| (b.root == entity).then_some(id)),
        };
        let Some(root_armature) = root else { continue };
        let Some(binding) = runtime
            .bindings
            .get(&root_armature)
            .filter(|b| b.root == entity)
        else {
            continue;
        };
        // A child-armature root removed on its own is not part of the public
        // lifecycle, but it must not leak: release its subtree's GPU assets and
        // factory registrations, keep the core armature alive (the parent slot's
        // display still references it and core disposes it with the parent), and
        // warn because the adapter cannot respawn it until the parent is rebuilt.
        let dispose_root = binding.parent.is_none();
        if !dispose_root {
            warn!(
                "DragonBones: child armature root {:?} was removed directly; releasing its subtree, but it will not be respawned until the parent armature is rebuilt",
                entity
            );
        }

        // Taking the binding before traversing its children makes every
        // later notification for this subtree a no-op.
        stack.push(root_armature);
        while let Some(armature_idx) = stack.pop() {
            let Some(binding) = runtime.bindings.remove(&armature_idx) else {
                continue;
            };
            if let Some(index) = &index {
                if let Some(children) = index.children.get(&armature_idx) {
                    stack.extend_from_slice(children);
                }
            } else {
                stack.extend(
                    runtime
                        .bindings
                        .iter()
                        .filter_map(|(&id, b)| (b.parent == Some(armature_idx)).then_some(id)),
                );
            }
            event_queue.unbind(armature_idx);
            for (_, mesh) in &binding.slots {
                image_pool.release(mesh.id(), &mut meshes);
            }
            for key in &binding.materials {
                material_cache.release(*key, &mut materials);
            }
            for material in &binding.dynamic_materials {
                materials.remove(material.id());
            }
            for (data_key, atlas_key) in &binding.extra_registrations {
                runtime.release_data(data_key, atlas_key);
            }
            runtime.release_data(&binding.dragon_bones_key, &binding.atlas_key);

            if binding.parent.is_none() {
                if let Ok(mut root) = commands.get_entity(binding.root) {
                    root.remove::<(
                        DragonBonesPlaybackState,
                        DragonBonesAnimationStatus,
                        DragonBonesArmatureState,
                        DragonBonesTextureStatus,
                    )>();
                }
                // Slots are Bevy children of the root, so they are already gone
                // when the root was despawned; this only matters if a user
                // removed the instance component while keeping the root alive.
                for (slot, _) in binding.slots {
                    if let Ok(mut slot_commands) = commands.get_entity(slot) {
                        slot_commands.despawn();
                    }
                }
            }
            // Child roots are descendants of the parent root; despawn explicitly
            // only for the component-removed-while-alive case (slot children are
            // despawned recursively by Bevy).
            if binding.parent.is_some()
                && let Ok(mut child_commands) = commands.get_entity(binding.root)
            {
                child_commands.despawn();
            }
        }

        if dispose_root {
            runtime.factory.dispose_armature(root_armature);
        }
    }
}

/// Result of spawning one armature's slot entities.
struct SpawnedSlots {
    slot_entities: Vec<Entity>,
    owned_slots: Vec<(Entity, Handle<Mesh>)>,
    material_keys: HashSet<MaterialKey>,
    dynamic_materials: Vec<Handle<DragonBonesMaterial>>,
}

/// Spawns one entity per slot of `armature_idx` under `parent`.
#[allow(clippy::too_many_arguments)]
fn spawn_armature_slots(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<DragonBonesMaterial>,
    material_cache: &mut DragonBonesMaterials,
    image_pool: &mut ImageMeshPool,
    runtime: &DragonBonesRuntime,
    parent: Entity,
    armature_idx: ArmatureIdx,
    atlas_pages: &[(Handle<Image>, UVec2)],
) -> Option<SpawnedSlots> {
    let armature = runtime
        .factory
        .armatures
        .get(armature_idx.index())
        .and_then(Option::as_ref)?;
    let armature_scale = armature.armature_data().scale;
    // Preflight all fallible lookups before acquiring the first slot.
    if atlas_pages.is_empty() {
        return None;
    }
    let mut slot_entities = Vec::with_capacity(armature.slots.len());
    let mut owned_slots = vec![(Entity::PLACEHOLDER, Handle::default()); armature.slots.len()];
    let mut dynamic_materials = Vec::new();
    // One shared material per (atlas page, blend mode) used by this armature;
    // the key set is what cleanup releases.
    let mut armature_materials: HashMap<MaterialKey, Handle<DragonBonesMaterial>> = HashMap::new();
    for slot in armature.get_slots() {
        let page_index = slot
            .texture_atlas_ref()
            .map_or(0, |atlas| atlas.index)
            .min(atlas_pages.len() - 1);
        let (atlas_image, atlas_size) = &atlas_pages[page_index];
        let blend = DragonBonesBlend::from_core(slot.blend_mode);
        let color_offset = crate::math::slot_color_offset(slot);
        let (material, offset_material) = if color_offset == Vec4::ZERO {
            let key = MaterialKey::new(atlas_image, blend);
            let material = if let Some(material) = armature_materials.get(&key) {
                material.clone()
            } else {
                let material = material_cache.acquire(atlas_image, blend, materials);
                armature_materials.insert(key, material.clone());
                material
            };
            (material, None)
        } else {
            // Non-zero offsets cannot use the shared material: make a
            // per-slot material whose uniform is updated in place.
            let material = materials.add(DragonBonesMaterial {
                texture: atlas_image.clone(),
                blend,
                color_offset,
            });
            dynamic_materials.push(material.clone());
            (material.clone(), Some(material))
        };
        let (entity, mesh) = render::spawn_slot(
            commands,
            meshes,
            runtime.share_image_meshes.then_some(&mut *image_pool),
            parent,
            armature_idx,
            armature,
            slot,
            &material,
            blend,
            atlas_image,
            *atlas_size,
            armature_scale,
            color_offset,
            offset_material,
        );
        slot_entities.push(entity);
        owned_slots[slot.idx.index()] = (entity, mesh);
    }
    let material_keys = armature_materials.into_keys().collect();
    Some(SpawnedSlots {
        slot_entities,
        owned_slots,
        material_keys,
        dynamic_materials,
    })
}

/// Child armature instances referenced by `armature`'s slot displays, paired
/// with the slot entity that displays them (deduplicated per child instance).
fn child_armature_refs(
    armature: &Armature,
    slot_entities: &[Entity],
) -> Vec<(ArmatureIdx, Entity)> {
    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    for (order, slot) in armature.get_slots().enumerate() {
        let Some(&slot_entity) = slot_entities.get(order) else {
            continue;
        };
        let mut candidates: Vec<ArmatureIdx> = slot
            .display_frames
            .iter()
            .filter_map(|frame| match frame.display {
                Some(DisplayHandle::Armature(idx)) => Some(idx),
                _ => None,
            })
            .collect();
        if let Some(child) = slot.child_armature {
            candidates.push(child);
        }
        for child in candidates {
            if seen.insert(child) {
                refs.push((child, slot_entity));
            }
        }
    }
    refs
}

/// Spawns nested root entities (and their slots) for every child armature below
/// `parent_idx`, recursively.
#[allow(clippy::too_many_arguments)]
fn spawn_child_armatures(
    commands: &mut Commands,
    runtime: &mut DragonBonesRuntime,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<DragonBonesMaterial>,
    material_cache: &mut DragonBonesMaterials,
    image_pool: &mut ImageMeshPool,
    event_queue: &DragonBonesEventQueue,
    parent_idx: ArmatureIdx,
    parent_slot_entities: &[Entity],
    atlas_pages: &AtlasPages,
) {
    let root = runtime.bindings[&parent_idx].root;
    let mut pending: Vec<(ArmatureIdx, Entity, ArmatureIdx)> = {
        let Some(parent) = runtime
            .factory
            .armatures
            .get(parent_idx.index())
            .and_then(Option::as_ref)
        else {
            return;
        };
        child_armature_refs(parent, parent_slot_entities)
            .into_iter()
            .map(|(child, slot)| (parent_idx, slot, child))
            .collect()
    };
    while let Some((parent_armature, parent_slot, child_idx)) = pending.pop() {
        if runtime.bindings.contains_key(&child_idx) {
            continue;
        }
        let Some((db_key, atlas_key)) = runtime
            .bindings
            .get(&parent_armature)
            .map(|binding| (binding.dragon_bones_key.clone(), binding.atlas_key.clone()))
        else {
            continue;
        };
        let child_root = commands
            .spawn((
                Transform::default(),
                Visibility::Hidden,
                ChildOf(parent_slot),
                DragonBonesChildArmature {
                    parent_slot,
                    parent: parent_armature,
                },
            ))
            .id();
        let Some(spawned) = spawn_armature_slots(
            commands,
            meshes,
            materials,
            material_cache,
            image_pool,
            runtime,
            child_root,
            child_idx,
            atlas_pages,
        ) else {
            commands.entity(child_root).despawn();
            continue;
        };
        let grandchildren = runtime
            .factory
            .armatures
            .get(child_idx.index())
            .and_then(Option::as_ref)
            .map(|child| child_armature_refs(child, &spawned.slot_entities))
            .unwrap_or_default();
        runtime.retain_data(&db_key, &atlas_key);
        runtime.bindings.insert(
            child_idx,
            ArmatureBinding {
                root: child_root,
                instance_id: event_queue.bind(child_idx, child_root, root),
                state_speeds: ArmatureBinding::initial_speeds(runtime.factory.armature(child_idx)),
                textures_dirty: true,
                slots: spawned.owned_slots,
                materials: spawned.material_keys,
                dynamic_materials: spawned.dynamic_materials,
                dragon_bones_key: db_key,
                atlas_sets: HashMap::from([(atlas_key.clone(), Arc::clone(atlas_pages))]),
                extra_registrations: Vec::new(),
                atlas_key,
                last_root: None,
                last_pose: None,
                parent: Some(parent_armature),
                last_visible: None,
            },
        );
        commands.entity(child_root).insert((
            DragonBonesInstance {
                armature: child_idx,
                slots: spawned.slot_entities,
            },
            DragonBonesPlaybackState::default(),
            DragonBonesAnimationStatus::default(),
            DragonBonesTextureStatus::default(),
        ));
        pending.extend(
            grandchildren
                .into_iter()
                .map(|(child, slot)| (child_idx, slot, child)),
        );
    }
}

/// Shared setup resources for the root and all nested displays.
#[derive(SystemParam)]
struct Builder<'w> {
    runtime: NonSendMut<'w, DragonBonesRuntime>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<DragonBonesMaterial>>,
    material_cache: ResMut<'w, DragonBonesMaterials>,
    image_pool: ResMut<'w, ImageMeshPool>,
    queue: NonSend<'w, DragonBonesEventQueue>,
}

impl Builder<'_> {
    fn assemble(
        &mut self,
        root: Entity,
        request: &DragonBonesArmature,
        assets: ResolvedAssets,
        commands: &mut Commands,
    ) -> Result<ArmatureIdx, BuildError> {
        let ResolvedAssets {
            skeleton,
            pages,
            db_key,
            atlas_key,
        } = assets;
        self.runtime
            .factory
            .data_map
            .entry(db_key.clone())
            .or_insert_with(|| Arc::clone(&skeleton.data));
        let atlas_pages = self.runtime.register_atlas(&atlas_key, &pages);
        let Some(id) = self.runtime.factory.build_armature(
            &request.armature_name,
            &db_key,
            "",
            &atlas_key,
            Box::new(BevyArmatureProxy::new(self.queue.clone())),
        ) else {
            self.runtime
                .drop_unretained_registration(&db_key, &atlas_key);
            return Err((
                DragonBonesLoadErrorKind::Build,
                format!("could not build armature `{}`", request.armature_name),
            ));
        };
        // No slot assets have been acquired on any of these error paths.
        let result = self.start_and_spawn(root, id, request, &atlas_pages, commands);
        let spawned = match result {
            Ok(slots) => slots,
            Err(error) => {
                self.runtime.factory.dispose_armature(id);
                self.runtime
                    .drop_unretained_registration(&db_key, &atlas_key);
                return Err(error);
            }
        };
        self.runtime.retain_data(&db_key, &atlas_key);
        let state_speeds = ArmatureBinding::initial_speeds(self.runtime.factory.armature(id));
        self.runtime.bindings.insert(
            id,
            ArmatureBinding {
                root,
                instance_id: self.queue.bind(id, root, root),
                state_speeds,
                textures_dirty: true,
                slots: spawned.owned_slots,
                materials: spawned.material_keys,
                dynamic_materials: spawned.dynamic_materials,
                dragon_bones_key: db_key,
                atlas_sets: HashMap::from([(atlas_key.clone(), Arc::clone(&atlas_pages))]),
                extra_registrations: Vec::new(),
                atlas_key,
                last_root: None,
                last_pose: None,
                parent: None,
                last_visible: None,
            },
        );
        spawn_child_armatures(
            commands,
            &mut self.runtime,
            &mut self.meshes,
            &mut self.materials,
            &mut self.material_cache,
            &mut self.image_pool,
            &self.queue,
            id,
            &spawned.slot_entities,
            &atlas_pages,
        );
        commands.entity(root).insert((
            DragonBonesInstance {
                armature: id,
                slots: spawned.slot_entities,
            },
            DragonBonesPlaybackState::default(),
            DragonBonesAnimationStatus::default(),
            DragonBonesTextureStatus::default(),
        ));
        Ok(id)
    }

    fn start_and_spawn(
        &mut self,
        root: Entity,
        id: ArmatureIdx,
        request: &DragonBonesArmature,
        pages: &AtlasPages,
        commands: &mut Commands,
    ) -> Result<SpawnedSlots, BuildError> {
        let clock = self.runtime.factory.root_clock();
        self.runtime
            .factory
            .attach_armature(clock, id)
            .map_err(|e| (DragonBonesLoadErrorKind::Clock, e.to_string()))?;
        let animation = &mut self.runtime.factory.armature_mut(id).animation;
        if let Some(name) = &request.animation {
            // Unlike play(Some(name)), play_config cannot return a previous
            // state on an invalid clip or failed timeline construction.
            if animation
                .play_config(&mut dragonbones_core::model::AnimationConfig {
                    animation: name.clone(),
                    fade_in_time: 0.,
                    ..default()
                })
                .is_none()
            {
                return Err((
                    DragonBonesLoadErrorKind::Build,
                    format!("could not start animation `{name}`"),
                ));
            }
        } else {
            // A skeleton with no default animation is a valid static pose.
            animation.play(None, -1);
        }
        self.runtime.factory.advance_one(id, 0.);
        spawn_armature_slots(
            commands,
            &mut self.meshes,
            &mut self.materials,
            &mut self.material_cache,
            &mut self.image_pool,
            &self.runtime,
            root,
            id,
            pages,
        )
        .ok_or_else(|| {
            (
                DragonBonesLoadErrorKind::Build,
                format!("failed to assemble slots for {id:?}"),
            )
        })
    }
}

#[allow(clippy::type_complexity)]
fn setup_armatures(
    mut commands: Commands,
    mut builder: Builder,
    assets: BuildAssets,
    mut ready: MessageWriter<DragonBonesReadyEvent>,
    mut failed: MessageWriter<DragonBonesLoadFailedEvent>,
    mut query: Query<(
        Entity,
        &DragonBonesArmature,
        Option<&DragonBonesInstance>,
        Option<&mut DragonBonesArmatureState>,
        Option<&DragonBonesExtraAtlases>,
        Has<DragonBonesRetry>,
    )>,
) {
    for (root, request, instance, state, extras, retry) in &mut query {
        let hash = request_hash(request, extras);
        if retry {
            commands.entity(root).remove::<DragonBonesRetry>();
            if let Some(instance) = instance {
                if let Some(binding) = builder.runtime.bindings.get(&instance.armature) {
                    for (image, _) in binding.atlas_sets.values().flat_map(|set| set.iter()) {
                        assets.reload_failed(image);
                    }
                }
            } else {
                assets.reload_failed(&request.skeleton);
                assets.reload_failed(&request.atlas);
                for handle in extras.into_iter().flat_map(|pages| &pages.0) {
                    assets.reload_failed(handle);
                }
            }
        }
        if instance.is_some() {
            // The request is a one-shot build descriptor. Ignore later field
            // changes but warn once per distinct request.
            if let Some(mut state) = state {
                if state.request_hash != hash {
                    warn!(
                        "DragonBones: changes to DragonBonesArmature `{}` after it was built are ignored (use DragonBonesCommand)",
                        request.armature_name
                    );
                    state.request_hash = hash;
                }
                if state.phase != DragonBonesArmaturePhase::Ready {
                    state.phase = DragonBonesArmaturePhase::Ready;
                }
            } else {
                commands.entity(root).insert(DragonBonesArmatureState {
                    phase: DragonBonesArmaturePhase::Ready,
                    request_hash: hash,
                });
            }
            continue;
        }
        let previous = state
            .as_deref()
            .filter(|s| s.request_hash == hash && !retry);
        if previous.is_some_and(|s| matches!(s.phase, DragonBonesArmaturePhase::Failed { .. }))
            && !assets.changed()
        {
            continue;
        }
        let result = assets.resolve(request, extras).and_then(|resolved| {
            resolved
                .map(|data| builder.assemble(root, request, data, &mut commands))
                .transpose()
        });
        let phase = match result {
            Ok(Some(armature)) => {
                ready.write(DragonBonesReadyEvent {
                    entity: root,
                    armature,
                });
                DragonBonesArmaturePhase::Ready
            }
            Ok(None) => DragonBonesArmaturePhase::WaitingForAssets,
            Err((kind, message)) => {
                if let Some(DragonBonesArmaturePhase::Failed { message: old }) =
                    previous.map(|state| &state.phase)
                    && old == &message
                {
                    continue;
                }
                warn!("DragonBones: {message}");
                failed.write(DragonBonesLoadFailedEvent {
                    entity: root,
                    kind,
                    message: message.clone(),
                });
                DragonBonesArmaturePhase::Failed { message }
            }
        };
        if previous.is_none_or(|s| s.phase != phase) {
            commands.entity(root).insert(DragonBonesArmatureState {
                phase,
                request_hash: hash,
            });
        }
    }
}

fn advance_dragonbones(time: Option<Res<Time>>, mut runtime: NonSendMut<DragonBonesRuntime>) {
    let delta = time.map_or(0.0, |time| time.delta_secs() as f64);
    runtime.factory.advance_time(delta);
}

#[cfg(test)]
#[path = "runtime_cross_data_tests.rs"]
mod cross_data_tests;
