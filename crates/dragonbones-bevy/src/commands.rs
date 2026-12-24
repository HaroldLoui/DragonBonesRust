//! Runtime command execution. Validate a target against both the ECS and
//! the binding table before accessing an arena slot.
use bevy::prelude::*;
use dragonbones_core::animation::StateId;
use dragonbones_core::armature::{Armature, DisplayHandle};
use dragonbones_core::core::enums::AnimationFadeOutMode;
use dragonbones_core::model::{AnimationConfig, DisplayData, DisplayKind, SkinData};
use std::sync::Arc;

use crate::loading::{atlas_key, ordered_pages};
use crate::player::{
    DragonBonesAction as Action, DragonBonesCommand, DragonBonesCommandError,
    DragonBonesCommandErrorKind as Kind, DragonBonesPlayConfig, DragonBonesStateAction as Control,
    DragonBonesTarget,
};
use crate::runtime::{
    ArmatureBinding, DragonBonesArmature, DragonBonesArmaturePhase, DragonBonesArmatureState,
    DragonBonesInstance, DragonBonesPlaybackState, DragonBonesRuntime,
};
use crate::{AtlasAsset, SkeletonAsset};

pub(crate) type CommandResult<T = ()> = Result<T, (Kind, String)>;

fn invalid(message: &str) -> (Kind, String) {
    (Kind::InvalidParameter, message.to_owned())
}

fn valid_number(value: f64, what: &str) -> CommandResult {
    if !value.is_finite() {
        return Err(invalid(what));
    }
    Ok(())
}

fn valid_weight(value: f64) -> CommandResult {
    if !(0.0..=1.0).contains(&value) {
        return Err(invalid("weight must be in 0..=1"));
    }
    Ok(())
}

fn valid_bone(arm: &Armature, name: &str) -> CommandResult {
    if arm.get_bone(name).is_none() {
        return Err((Kind::BoneNotFound, format!("bone `{name}` not found")));
    }
    Ok(())
}

fn set_speeds(arm: &mut Armature, binding: &ArmatureBinding, playback: &DragonBonesPlaybackState) {
    arm.animation.for_each_state_mut(|id, state| {
        state.time_scale = if playback.paused {
            0.0
        } else {
            binding.desired_speed(id, playback.time_scale)
        };
    });
}

fn override_speed(
    arm: &mut Armature,
    binding: &mut ArmatureBinding,
    id: StateId,
    speed: f64,
    paused: bool,
) {
    if let Some((_, previous)) = binding.state_speeds.iter_mut().find(|(key, _)| *key == id) {
        *previous = speed;
    } else {
        binding.state_speeds.push((id, speed));
    }
    if let Some(state) = arm.animation.state_mut(id) {
        state.time_scale = if paused { 0.0 } else { speed };
    }
}

fn play_config(
    arm: &mut Armature,
    binding: &mut ArmatureBinding,
    playback: &mut DragonBonesPlaybackState,
    config: &DragonBonesPlayConfig,
) -> CommandResult {
    valid_number(config.position, "position must be finite")?;
    valid_number(config.fade_in_time, "fade duration must be finite")?;
    valid_weight(config.weight)?;
    let speed = config.time_scale.unwrap_or(playback.time_scale);
    valid_number(speed, "playback speed must be finite")?;
    for (bone, _) in &config.bone_mask {
        valid_bone(arm, bone)?;
    }
    // Single is idempotent. Core would return the existing id without
    // starting a playback, so do not apply adapter-side mask/speed settings.
    if config.fade_out_mode == AnimationFadeOutMode::Single
        && arm.animation.states().any(|(_, s)| {
            s.layer == config.layer && s.animation_name == config.animation && !s.is_fade_out()
        })
    {
        return Ok(());
    }
    let mut core = AnimationConfig {
        animation: config.animation.clone(),
        play_times: config.play_times,
        fade_in_time: config.fade_in_time,
        time_scale: speed,
        position: config.position,
        group: config.group.clone(),
        layer: config.layer,
        weight: config.weight,
        additive: config.additive,
        fade_out_mode: config.fade_out_mode,
        reset_to_pose: config.reset_to_pose,
        display_control: config.display_control,
        ..AnimationConfig::default()
    };
    let Some(id) = arm.animation.play_config(&mut core) else {
        return Err((
            Kind::AnimationNotFound,
            format!("animation `{}` does not exist", config.animation),
        ));
    };
    // Expand recursive masks before the first timeline rebuild.
    if let Some(state) = arm.animation.state_mut(id) {
        for (bone, recursive) in &config.bone_mask {
            state.add_bone_mask(bone, *recursive, &arm.bones);
        }
    }
    if config.fade_out_mode == AnimationFadeOutMode::All {
        // Preserve the original armature-wide speed policy for a full switch.
        if config.time_scale.is_some() {
            playback.time_scale = speed;
            binding.state_speeds.clear();
        }
    } else if config.time_scale.is_some() {
        override_speed(arm, binding, id, speed, playback.paused);
    }
    set_speeds(arm, binding, playback);
    Ok(())
}

fn seek(arm: &mut Armature, id: StateId, seconds: f64) -> CommandResult {
    valid_number(seconds, "seek position must be finite")?;
    if !arm.animation.state(id).is_some_and(|s| s.total_time() > 0.) {
        return Err(invalid("current animation has zero duration"));
    }
    arm.animation.seek_state(id, seconds);
    Ok(())
}

fn apply_control(
    arm: &mut Armature,
    binding: &mut ArmatureBinding,
    paused: bool,
    target: &DragonBonesTarget,
    action: &Control,
) -> CommandResult {
    // Resolve the entire selection before making any mutation. Its size is
    // bounded by the number of active states, not the number of timelines.
    let ids: Vec<_> = arm
        .animation
        .states()
        .filter_map(|(id, state)| {
            let selected = match target {
                DragonBonesTarget::State(handle) => {
                    handle.instance == binding.instance_id && handle.state == id
                }
                DragonBonesTarget::Group(group) => state.group == *group,
                DragonBonesTarget::Layer(layer) => state.layer == *layer,
            };
            selected.then_some(id)
        })
        .collect();
    if ids.is_empty() {
        return Err((
            Kind::StateNotFound,
            format!("no active animation state for {target:?}"),
        ));
    }
    match action {
        Control::SetSpeed(speed) => valid_number(*speed, "playback speed must be finite")?,
        Control::SetWeight(weight) => valid_weight(*weight)?,
        Control::Seek(seconds) => {
            valid_number(*seconds, "seek position must be finite")?;
            if ids.iter().any(|&id| {
                arm.animation
                    .state(id)
                    .is_none_or(|s| s.total_time() <= 0.0)
            }) {
                return Err(invalid("selected animation has zero duration"));
            }
        }
        Control::FadeOut(duration) => valid_number(*duration, "fade duration must be finite")?,
        Control::AddBoneMask { bone, .. } | Control::RemoveBoneMask { bone, .. } => {
            valid_bone(arm, bone)?
        }
        Control::ClearBoneMask => {}
    }
    for id in ids {
        match action {
            Control::Seek(seconds) => {
                arm.animation.seek_state(id, *seconds);
            }
            Control::SetSpeed(speed) => override_speed(arm, binding, id, *speed, paused),
            Control::FadeOut(duration) => arm
                .animation
                .fade_out_state_and_children(id, *duration, true),
            Control::SetWeight(weight) => arm.animation.state_mut(id).unwrap().set_weight(*weight),
            Control::AddBoneMask { bone, recursive } => arm
                .animation
                .state_mut(id)
                .unwrap()
                .add_bone_mask(bone, *recursive, &arm.bones),
            Control::RemoveBoneMask { bone, recursive } => arm
                .animation
                .state_mut(id)
                .unwrap()
                .remove_bone_mask(bone, *recursive, &arm.bones),
            Control::ClearBoneMask => arm.animation.state_mut(id).unwrap().remove_all_bone_mask(),
        }
    }
    Ok(())
}

fn apply(
    arm: &mut Armature,
    action: &Action,
    binding: &mut ArmatureBinding,
    playback: &mut DragonBonesPlaybackState,
) -> CommandResult {
    match action {
        Action::Play {
            animation,
            play_times,
        } => {
            // Core play(None) resumes the last state and play(bad_name) can
            // return the previous id. Select and verify the clip explicitly.
            let name = animation
                .as_ref()
                .or(arm.armature_data().default_animation.as_ref())
                .ok_or_else(|| (Kind::AnimationNotFound, "no default animation".to_owned()))?;
            let config = DragonBonesPlayConfig::new(name).with_play_times(*play_times);
            return play_config(arm, binding, playback, &config);
        }
        Action::PlayConfig(config) => return play_config(arm, binding, playback, config),
        Action::Control { target, action } => {
            return apply_control(arm, binding, playback.paused, target, action);
        }
        Action::Stop => arm.animation.stop(None),
        Action::Pause | Action::Resume => {
            playback.paused = matches!(action, Action::Pause);
            set_speeds(arm, binding, playback);
        }
        Action::SetSpeed(speed) => {
            valid_number(*speed, "playback speed must be finite")?;
            binding.state_speeds.clear();
            playback.time_scale = *speed;
            set_speeds(arm, binding, playback);
        }
        Action::Seek { .. } | Action::SeekProgress { .. } => {
            let id = arm.animation.primary_state().ok_or_else(|| {
                (
                    Kind::NoActiveState,
                    "no active animation state to seek".to_owned(),
                )
            })?;
            let seconds = match action {
                Action::Seek { position } => *position,
                Action::SeekProgress { fraction } => {
                    valid_number(*fraction, "seek progress must be finite")?;
                    arm.animation.state(id).unwrap().total_time() * fraction.clamp(0., 1.)
                }
                _ => unreachable!(),
            };
            return seek(arm, id, seconds);
        }
        Action::SetLoop { play_times } => arm.animation.set_play_times(*play_times),
        Action::SetLayer { layer } => arm.animation.for_each_state_mut(|_, s| s.layer = *layer),
        Action::SetGroup { group } => arm
            .animation
            .for_each_state_mut(|_, s| s.group.clone_from(group)),
        Action::FadeIn {
            animation,
            duration,
        } => {
            return play_config(
                arm,
                binding,
                playback,
                &DragonBonesPlayConfig::new(animation)
                    .with_fade_in_time(*duration)
                    .with_fade_out_mode(AnimationFadeOutMode::SameLayerAndGroup),
            );
        }
        Action::FadeOut { duration } => {
            valid_number(*duration, "fade duration must be finite")?;
            arm.animation.for_each_state_mut(|_, s| {
                s.fade_out(*duration, true);
            });
        }
        Action::SetSlotTint { slot, color } => {
            if ![
                color.red_multiplier,
                color.green_multiplier,
                color.blue_multiplier,
                color.alpha_multiplier,
                color.red_offset,
                color.green_offset,
                color.blue_offset,
                color.alpha_offset,
            ]
            .into_iter()
            .all(f64::is_finite)
            {
                return Err(invalid("color values must be finite"));
            }
            let id = arm
                .get_slot(slot)
                .ok_or_else(|| (Kind::SlotNotFound, format!("slot `{slot}` not found")))?;
            arm.slots[id.index()].set_color(*color);
        }
        Action::SetSlotVisible { slot, visible } => {
            let id = arm
                .get_slot(slot)
                .ok_or_else(|| (Kind::SlotNotFound, format!("slot `{slot}` not found")))?;
            arm.slots[id.index()].set_visible(*visible);
        }
        Action::SetArmatureAlpha(alpha) => {
            if !(0.0..=1.0).contains(alpha) {
                return Err(invalid("armature alpha must be in 0..=1"));
            }
            arm.set_alpha(*alpha);
        }
        Action::SetFlip { flip_x, flip_y } => {
            if let Some(value) = flip_x {
                arm.set_flip_x(*value);
            }
            if let Some(value) = flip_y {
                arm.set_flip_y(*value);
            }
        }
        Action::ReplaceAtlas { .. }
        | Action::ReplaceSkin { .. }
        | Action::ReplaceSkinFrom { .. }
        | Action::ReplaceDisplay { .. }
        | Action::SetCacheFrameRate(_) => unreachable!("factory command"),
    }
    Ok(())
}

fn set_cache_rate(
    runtime: &mut DragonBonesRuntime,
    instance: &DragonBonesInstance,
    rate: f64,
) -> CommandResult {
    if !rate.is_finite() || rate < 0.0 {
        return Err(invalid("cache frame rate must be finite and nonnegative"));
    }
    let arm = runtime.factory.armature(instance.armature);
    let actual = arm.cache_frame_rate();
    if actual > 0.0 && actual != rate {
        return Err((
            Kind::CacheRateLocked,
            format!("pose cache already initialized at {actual} Hz"),
        ));
    }
    if arm.armature_data().animations.values().any(|clip| {
        let frames = (rate * clip.scale).ceil().max(1.) * clip.duration;
        !frames.is_finite() || frames >= f64::from(i32::MAX)
    }) {
        return Err(invalid(
            "cache frame count exceeds the Core frame index range",
        ));
    }
    runtime
        .factory
        .set_armature_cache_frame_rate(instance.armature, rate);
    Ok(())
}

/// Apply commands before the frame's advance, rejecting stale entity/index pairs.
#[allow(clippy::type_complexity)]
pub(crate) fn apply_dragonbones_commands(
    mut commands: MessageReader<DragonBonesCommand>,
    mut errors: MessageWriter<DragonBonesCommandError>,
    mut instances: Query<(
        Option<&DragonBonesInstance>,
        Option<&mut DragonBonesPlaybackState>,
        Option<&DragonBonesArmatureState>,
        Has<DragonBonesArmature>,
    )>,
    mut runtime: NonSendMut<DragonBonesRuntime>,
    atlases: Res<Assets<AtlasAsset>>,
    skeletons: Res<Assets<SkeletonAsset>>,
) {
    for command in commands.read() {
        let entity = command.armature;
        let mut report = |kind, message| {
            errors.write(DragonBonesCommandError {
                armature: entity,
                kind,
                message,
            });
        };
        let Ok((instance, playback, state, requested)) = instances.get_mut(entity) else {
            report(
                Kind::EntityNotFound,
                format!("entity {entity:?} no longer exists"),
            );
            continue;
        };
        let Some(instance) = instance else {
            let (kind, message) = match state.map(|s| &s.phase) {
                Some(DragonBonesArmaturePhase::Failed { message }) => {
                    (Kind::BuildFailed, message.clone())
                }
                _ if requested => (Kind::NotReady, "armature is not ready yet".to_owned()),
                _ => (
                    Kind::NotArmature,
                    "entity has no DragonBonesInstance".to_owned(),
                ),
            };
            report(kind, message);
            continue;
        };
        let id = instance.armature;
        let runtime = &mut *runtime;
        let Some(binding) = runtime.bindings.get_mut(&id).filter(|b| b.root == entity) else {
            report(
                Kind::StaleInstance,
                format!("entity {entity:?} does not own armature {id:?}"),
            );
            continue;
        };
        let Some(Some(arm)) = runtime.factory.armatures.get_mut(id.index()) else {
            report(Kind::StaleInstance, format!("armature {id:?} is not built"));
            continue;
        };
        let result = match &command.action {
            Action::SetCacheFrameRate(rate) => set_cache_rate(runtime, instance, *rate),
            Action::ReplaceAtlas { page, atlas } => {
                apply_replace_atlas(runtime, instance, *page, atlas, &atlases)
            }
            Action::ReplaceSkin { skin } => apply_replace_skin(runtime, instance, skin),
            Action::ReplaceSkinFrom {
                source_armature,
                skin,
                skeleton,
                atlases: pages,
            } => apply_replace_skin_from(
                runtime,
                instance,
                source_armature,
                skin,
                skeleton,
                pages,
                &skeletons,
                &atlases,
            ),
            Action::ReplaceDisplay { slot, display } => {
                apply_replace_display(runtime, instance, slot, display.as_deref())
            }
            action => {
                let mut playback = playback;
                let mut fallback = DragonBonesPlaybackState::default();
                apply(
                    arm,
                    action,
                    binding,
                    playback.as_deref_mut().unwrap_or(&mut fallback),
                )
            }
        };
        if let Err((kind, message)) = result {
            report(kind, message);
        } else {
            if matches!(
                command.action,
                Action::ReplaceSkin { .. }
                    | Action::ReplaceSkinFrom { .. }
                    | Action::ReplaceDisplay { .. }
            ) {
                runtime.bindings.get_mut(&id).unwrap().last_pose = None;
            }
            runtime.factory.advance_one(id, 0.);
        }
    }
}

fn binding_dragon_bones_key(
    runtime: &DragonBonesRuntime,
    armature: dragonbones_core::armature::ArmatureIdx,
) -> CommandResult<String> {
    runtime
        .bindings
        .get(&armature)
        .map(|binding| binding.dragon_bones_key.clone())
        .ok_or_else(|| {
            (
                Kind::StaleInstance,
                format!("armature {armature:?} has no adapter binding"),
            )
        })
}

/// Replaces one atlas page and refreshes every slot that samples it.
fn apply_replace_atlas(
    runtime: &mut DragonBonesRuntime,
    instance: &DragonBonesInstance,
    page: usize,
    atlas: &Handle<AtlasAsset>,
    atlases: &Assets<AtlasAsset>,
) -> CommandResult {
    let asset = atlases.get(atlas).ok_or_else(|| {
        (
            Kind::AssetNotLoaded,
            format!("atlas asset {atlas:?} is not loaded"),
        )
    })?;
    let atlas_key = runtime
        .bindings
        .get(&instance.armature)
        .map(|binding| binding.atlas_key.clone())
        .ok_or_else(|| {
            (
                Kind::StaleInstance,
                format!("armature {:?} has no adapter binding", instance.armature),
            )
        })?;
    let Some(registration) = runtime.atlas_refs.get_mut(&atlas_key) else {
        return Err((
            Kind::StaleInstance,
            format!("atlas registration `{atlas_key}` is missing"),
        ));
    };
    let Some(target) = runtime
        .factory
        .atlas_map
        .get_mut(&atlas_key)
        .and_then(|list| list.get_mut(page))
    else {
        return Err((
            Kind::AtlasPageNotFound,
            format!("atlas page {page} does not exist"),
        ));
    };
    if page >= registration.pages.len() {
        return Err((
            Kind::AtlasPageNotFound,
            format!("atlas page {page} has no image binding"),
        ));
    }
    // Validate every referencing frame before committing the page. An inactive
    // display may be selected by the very next animation tick.
    for (id, binding) in &runtime.bindings {
        if !binding.atlas_sets.contains_key(&atlas_key) {
            continue;
        }
        let Some(Some(arm)) = runtime.factory.armatures.get(id.index()) else {
            return Err((Kind::StaleInstance, format!("armature {id:?} is not built")));
        };
        for frame in arm.slots.iter().flat_map(|slot| &slot.display_frames) {
            if frame
                .texture_atlas
                .as_ref()
                .is_some_and(|at| at.name == atlas_key && at.index == page)
                && let Some(texture) = &frame.texture_data
                && !asset.data.textures.contains_key(&texture.name)
            {
                return Err((
                    Kind::TextureNotFound,
                    format!("atlas page {page} lacks texture `{}`", texture.name),
                ));
            }
        }
    }
    target.copy_from(&asset.data);
    Arc::make_mut(&mut registration.pages)[page] = asset.page();
    for (&id, binding) in &mut runtime.bindings {
        let Some(pages) = binding.atlas_sets.get_mut(&atlas_key) else {
            continue;
        };
        *pages = Arc::clone(&registration.pages);
        binding.textures_dirty = true;
        binding.last_pose = None;
        runtime.factory.refresh_atlas_page(id, &atlas_key, page);
        if id != instance.armature {
            runtime.factory.advance_one(id, 0.0);
        }
    }
    Ok(())
}

fn check_texture(
    runtime: &DragonBonesRuntime,
    atlas: &str,
    display: &DisplayData,
) -> CommandResult {
    if matches!(
        display.kind,
        DisplayKind::Image { .. } | DisplayKind::Mesh { .. }
    ) && !runtime
        .factory
        .get_texture_atlas_data(atlas)
        .is_some_and(|pages| {
            pages
                .iter()
                .any(|page| page.get_texture(&display.path).is_some())
        })
    {
        return Err((
            Kind::TextureNotFound,
            format!(
                "missing texture `{}` for display `{}`",
                display.path, display.name
            ),
        ));
    }
    Ok(())
}

/// Validate the same slot selection and fallback as Core before any writes.
/// An existing nested display can be inherited unchanged from the local
/// default skin. Core checks that the original child binding is still intact.
fn check_skin(
    runtime: &DragonBonesRuntime,
    instance: &DragonBonesInstance,
    db: &str,
    atlas: &str,
    skin: &SkinData,
    cross_data: bool,
) -> CommandResult {
    let source = runtime.factory.get_armature_data(&skin.parent, db);
    let fallback = source.and_then(|arm| arm.get_skin(arm.default_skin.as_deref()?));
    for slot in &runtime.factory.armature(instance.armature).slots {
        let name = &slot.slot_name;
        let explicit = skin.get_displays(name);
        let displays = explicit.or_else(|| fallback?.get_displays(name));
        if (cross_data || explicit.is_some())
            && slot
                .display_frames
                .iter()
                .any(|frame| matches!(frame.display, Some(DisplayHandle::Armature(_))))
        {
            return Err((
                Kind::UnsupportedSkin,
                format!("cannot replace a live child in slot `{name}`"),
            ));
        }
        for display in displays.into_iter().flatten().flatten() {
            if matches!(display.kind, DisplayKind::Armature { .. })
                && (cross_data || explicit.is_some())
            {
                return Err((
                    Kind::UnsupportedSkin,
                    format!("cannot create a child in slot `{name}`"),
                ));
            }
            check_texture(runtime, atlas, display)?;
        }
    }
    Ok(())
}

/// Reuse the source's canonical atlas registration, including any page
/// replacements committed since the source was first loaded.
#[allow(clippy::too_many_arguments)]
fn apply_replace_skin_from(
    runtime: &mut DragonBonesRuntime,
    instance: &DragonBonesInstance,
    source_armature: &str,
    skin_name: &str,
    skeleton_handle: &Handle<crate::asset::SkeletonAsset>,
    atlas_handles: &[Handle<AtlasAsset>],
    skeletons: &Assets<crate::asset::SkeletonAsset>,
    atlases: &Assets<AtlasAsset>,
) -> CommandResult {
    let source = skeletons.get(skeleton_handle).ok_or_else(|| {
        (
            Kind::AssetNotLoaded,
            format!("source skeleton {skeleton_handle:?} is not loaded"),
        )
    })?;
    let skin = source
        .data
        .armatures
        .get(source_armature)
        .and_then(|armature| armature.get_skin(skin_name))
        .ok_or_else(|| {
            (
                Kind::SkinNotFound,
                format!("skin `{skin_name}` not found in source armature `{source_armature}`"),
            )
        })?;

    let source_db_key = format!("{}::{:?}", source.data.name, skeleton_handle.id());
    let Some((primary, extras)) = atlas_handles.split_first() else {
        return Err((
            Kind::AtlasPageNotFound,
            "cross-data skin replacement needs at least one atlas".to_owned(),
        ));
    };
    let handles = ordered_pages(primary, extras);
    let source_atlas_key = atlas_key(&source_db_key, handles.clone());
    let mut pages = Vec::with_capacity(atlas_handles.len());
    for handle in handles {
        let page = atlases.get(handle).ok_or_else(|| {
            (
                Kind::AssetNotLoaded,
                format!("source atlas {handle:?} is not loaded"),
            )
        })?;
        pages.push(page);
    }

    if !runtime.bindings.contains_key(&instance.armature) {
        return Err((
            Kind::StaleInstance,
            format!("armature {:?} has no adapter binding", instance.armature),
        ));
    }
    runtime
        .factory
        .data_map
        .entry(source_db_key.clone())
        .or_insert_with(|| Arc::clone(&source.data));
    let pages = runtime.register_atlas(&source_atlas_key, &pages);

    if let Err(error) = check_skin(
        runtime,
        instance,
        &source_db_key,
        &source_atlas_key,
        skin,
        true,
    ) {
        runtime.drop_unretained_registration(&source_db_key, &source_atlas_key);
        return Err(error);
    }
    if !runtime.factory.replace_skin_with_atlas(
        instance.armature,
        &source_db_key,
        &source_atlas_key,
        skin,
        true,
        &[],
    ) {
        runtime.drop_unretained_registration(&source_db_key, &source_atlas_key);
        return Err((
            Kind::UnsupportedSkin,
            format!(
                "cross-data skin `{skin_name}` could not be applied to armature {:?}",
                instance.armature
            ),
        ));
    }
    let binding = runtime
        .bindings
        .get_mut(&instance.armature)
        .expect("checked binding");
    if !binding.atlas_sets.contains_key(&source_atlas_key) {
        binding.atlas_sets.insert(source_atlas_key.clone(), pages);
        binding.textures_dirty = true;
        binding
            .extra_registrations
            .push((source_db_key.clone(), source_atlas_key.clone()));
        runtime.retain_data(&source_db_key, &source_atlas_key);
    }
    Ok(())
}

/// Applies a skin replacement and immediately flushes the display-data dirty
/// flags so the adapter's content fingerprint changes in the same frame.
fn apply_replace_skin(
    runtime: &mut DragonBonesRuntime,
    instance: &DragonBonesInstance,
    skin_name: &str,
) -> CommandResult {
    let armature = runtime.factory.armature(instance.armature);
    let armature_name = armature.armature_name.clone();
    // Keep an independent Arc so the factory can update its instance
    // without cloning every slot's display list on each costume change.
    let source = Arc::clone(&armature.data);
    let db_key = binding_dragon_bones_key(runtime, instance.armature)?;
    let skin = source
        .armatures
        .get(&armature_name)
        .and_then(|data| data.get_skin(skin_name))
        .ok_or_else(|| {
            (
                Kind::SkinNotFound,
                format!("skin `{skin_name}` not found in armature `{armature_name}`"),
            )
        })?;

    let atlas = &runtime.bindings[&instance.armature].atlas_key;
    check_skin(runtime, instance, &db_key, atlas, skin, false)?;
    if !runtime
        .factory
        .replace_skin(instance.armature, &db_key, skin, false, &[])
    {
        return Err((
            Kind::UnsupportedSkin,
            format!("skin `{skin_name}` could not be applied to armature `{armature_name}`"),
        ));
    }
    Ok(())
}

/// Replaces (or clears) one slot's display and flushes dirty display data.
fn apply_replace_display(
    runtime: &mut DragonBonesRuntime,
    instance: &DragonBonesInstance,
    slot_name: &str,
    display_name: Option<&str>,
) -> CommandResult {
    let armature_name = runtime
        .factory
        .armature(instance.armature)
        .armature_name
        .clone();
    let db_key = binding_dragon_bones_key(runtime, instance.armature)?;
    let slot_idx = runtime
        .factory
        .armature(instance.armature)
        .get_slot(slot_name)
        .ok_or_else(|| {
            (
                Kind::SlotNotFound,
                format!("slot `{slot_name}` not found in armature `{armature_name}`"),
            )
        })?;

    let arm = runtime.factory.armature(instance.armature);
    let slot = &arm.slots[slot_idx.index()];
    let current = slot.display_frames.get(slot.display_index.max(0) as usize);
    if current.is_none() && display_name.is_some() {
        return Err((
            Kind::DisplayNotFound,
            format!("slot `{slot_name}` has no display frame to replace"),
        ));
    }
    let definition = arm.armature_data();
    let display = display_name.and_then(|name| {
        definition
            .get_skin(definition.default_skin.as_deref()?)?
            .get_display(slot_name, name)
    });
    if current.is_some_and(|frame| matches!(frame.display, Some(DisplayHandle::Armature(_))))
        || display.is_some_and(|display| matches!(display.kind, DisplayKind::Armature { .. }))
    {
        return Err((
            Kind::UnsupportedDisplay,
            format!("slot `{slot_name}` cannot replace or create a child armature"),
        ));
    }
    if let Some(display) = display {
        check_texture(runtime, &arm.texture_atlas_name, display)?;
        // Core's low-level replaceDisplayData ignores the raw display by
        // design. Selecting it by name should undo the previous override.
        if current.is_some_and(|frame| {
            frame.display_data.is_some() && frame.raw_display_data.as_deref() == Some(display)
        }) {
            let index = slot.display_index.max(0);
            runtime.factory.armature_mut(instance.armature).slots[slot_idx.index()]
                .replace_display_data(None, index);
        }
    }
    let applied = match display_name {
        Some(display_name) => runtime.factory.replace_slot_display(
            &armature_name,
            &db_key,
            slot_name,
            display_name,
            instance.armature,
            slot_idx,
            -1,
        ),
        None => {
            runtime
                .factory
                .replace_display(instance.armature, slot_idx, None, -1);
            true
        }
    };
    if !applied {
        return Err((
            Kind::DisplayNotFound,
            format!(
                "display `{}` not found in slot `{slot_name}` of armature `{armature_name}`",
                display_name.unwrap_or("<none>")
            ),
        ));
    }
    Ok(())
}
