//! Armature assembly and page images have independent lifetimes.
use bevy::asset::LoadState;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use dragonbones_core::armature::ArmatureIdx;
use std::fmt::Write;

use crate::runtime::ArmatureBinding;
use crate::{
    AtlasAsset, DragonBonesArmature, DragonBonesExtraAtlases, DragonBonesInstance,
    DragonBonesRuntime, SkeletonAsset,
};

/// Emitted once after a build request succeeds. The instance accepts commands
/// even if some page images are still loading. Read [`DragonBonesTextureStatus`]
/// when the images must also be available.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragonBonesReadyEvent {
    pub entity: Entity,
    pub armature: ArmatureIdx,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragonBonesLoadErrorKind {
    Skeleton,
    Atlas {
        page: usize,
    },
    /// An image failed independently of the command-ready instance.
    Texture {
        page: usize,
        image: AssetId<Image>,
    },
    ArmatureNotFound,
    AnimationNotFound,
    Clock,
    Build,
}

/// One message per failure transition. A [`DragonBonesLoadErrorKind::Texture`]
/// error leaves the instance usable. Other errors fail the build request.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct DragonBonesLoadFailedEvent {
    pub entity: Entity,
    pub kind: DragonBonesLoadErrorKind,
    pub message: String,
}

/// Insert on a request entity to retry a failed build or reload failed asset
/// paths. Consumed during Setup. Never rebuilds a working instance.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct DragonBonesRetry;

/// State of an individual image in the main world, independent of GPU upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DragonBonesTextureState {
    /// A placeholder or externally managed image with no known asset state.
    Untracked,
    Loading,
    Ready,
    Failed {
        message: String,
    },
}

/// One atlas page. Extra skin registrations have their own zero-based page
/// numbers, so use `image` or `atlas_key` to disambiguate them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragonBonesTexturePage {
    pub atlas_key: String,
    pub page: usize,
    pub image: AssetId<Image>,
    pub state: DragonBonesTextureState,
}

/// Images registered with the armature, primary set first, then any
/// cross-skeleton skins in registration order.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct DragonBonesTextureStatus {
    pages: Vec<DragonBonesTexturePage>,
}

impl DragonBonesTextureStatus {
    #[must_use]
    pub fn pages(&self) -> &[DragonBonesTexturePage] {
        &self.pages
    }

    /// Untracked placeholders do not count as ready.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        !self.pages.is_empty()
            && self
                .pages
                .iter()
                .all(|p| p.state == DragonBonesTextureState::Ready)
    }

    fn register(&mut self, binding: &ArmatureBinding) {
        let keys = std::iter::once(&binding.atlas_key)
            .chain(binding.extra_registrations.iter().map(|(_, atlas)| atlas));
        let mut index = 0;
        for key in keys {
            for (page, (handle, _)) in binding.atlas_sets[key].iter().enumerate() {
                let image = handle.id();
                if !self
                    .pages
                    .get(index)
                    .is_some_and(|p| p.image == image && p.atlas_key == *key && p.page == page)
                {
                    let descriptor = DragonBonesTexturePage {
                        atlas_key: key.clone(),
                        page,
                        image,
                        state: DragonBonesTextureState::Untracked,
                    };
                    if index == self.pages.len() {
                        self.pages.push(descriptor);
                    } else {
                        self.pages[index] = descriptor;
                    }
                }
                index += 1;
            }
        }
        self.pages.truncate(index);
    }
}

pub(crate) type BuildError = (DragonBonesLoadErrorKind, String);

/// Assets are validated before Core data or GPU resources are registered.
#[derive(SystemParam)]
pub(crate) struct BuildAssets<'w> {
    server: Res<'w, AssetServer>,
    skeletons: Res<'w, Assets<SkeletonAsset>>,
    atlases: Res<'w, Assets<AtlasAsset>>,
}

pub(crate) struct ResolvedAssets<'a> {
    pub skeleton: &'a SkeletonAsset,
    pub pages: Vec<&'a AtlasAsset>,
    pub db_key: String,
    pub atlas_key: String,
}

/// Normal builds and skin imports must agree about page order and ownership.
pub(crate) fn ordered_pages<'a>(
    primary: &'a Handle<AtlasAsset>,
    extras: &'a [Handle<AtlasAsset>],
) -> impl Iterator<Item = &'a Handle<AtlasAsset>> + Clone {
    std::iter::once(primary).chain(
        extras
            .iter()
            .enumerate()
            .filter_map(move |(index, handle)| {
                (handle != primary && !extras[..index].contains(handle)).then_some(handle)
            }),
    )
}

pub(crate) fn atlas_key<'a>(
    db_key: &str,
    handles: impl Iterator<Item = &'a Handle<AtlasAsset>>,
) -> String {
    let mut key = db_key.to_owned();
    for handle in handles {
        write!(key, "::{:?}", handle.id()).unwrap();
    }
    key
}

impl BuildAssets<'_> {
    pub fn changed(&self) -> bool {
        self.skeletons.is_changed() || self.atlases.is_changed()
    }

    /// A typed request transitions a failed handle to Loading immediately.
    /// Keeping the original handle alive preserves its identity and lets
    /// a second failure be reported once for the new attempt.
    pub fn reload_failed<A: Asset>(&self, handle: &Handle<A>) {
        if let Some(path) = handle.path()
            && matches!(
                self.server.get_load_state(handle.id()),
                Some(LoadState::Failed(_))
            )
        {
            let _ = self.server.load::<A>(path.clone());
        }
    }

    pub fn resolve(
        &self,
        request: &DragonBonesArmature,
        extras: Option<&DragonBonesExtraAtlases>,
    ) -> Result<Option<ResolvedAssets<'_>>, BuildError> {
        use DragonBonesLoadErrorKind as Kind;
        let skeleton = self.skeletons.get(&request.skeleton);
        if skeleton.is_none()
            && let Some(LoadState::Failed(error)) =
                self.server.get_load_state(request.skeleton.id())
        {
            return Err((
                Kind::Skeleton,
                format!("skeleton {:?}: {error}", request.skeleton),
            ));
        }

        // The primary page comes first, followed by unique extra handles.
        // Visit every missing page so a pending load can't mask a failure.
        let handles = ordered_pages(
            &request.atlas,
            extras.map_or(&[], |extra| extra.0.as_slice()),
        );
        let mut pending = false;
        for (index, handle) in handles.clone().enumerate() {
            if self.atlases.contains(handle) {
                continue;
            }
            pending = true;
            if let Some(LoadState::Failed(error)) = self.server.get_load_state(handle.id()) {
                return Err((
                    Kind::Atlas { page: index },
                    format!("atlas page {index} {handle:?}: {error}"),
                ));
            }
        }
        let Some(skeleton) = skeleton.filter(|_| !pending) else {
            return Ok(None);
        };
        let definition = skeleton
            .data
            .armatures
            .get(&request.armature_name)
            .ok_or_else(|| {
                (
                    Kind::ArmatureNotFound,
                    format!(
                        "armature `{}` not found in skeleton {:?}",
                        request.armature_name, request.skeleton
                    ),
                )
            })?;
        if let Some(name) = &request.animation
            && !definition.animations.contains_key(name)
        {
            return Err((
                Kind::AnimationNotFound,
                format!(
                    "initial animation `{name}` not found in armature `{}`",
                    request.armature_name
                ),
            ));
        }
        // Authored names can coincide across files. Include the skeleton
        // handle and the entire ordered set of page handles in the key.
        let db_key = format!("{}::{:?}", skeleton.data.name, request.skeleton.id());
        let atlas_key = atlas_key(&db_key, handles.clone());
        let pages = handles
            .map(|h| self.atlases.get(h).expect("checked page"))
            .collect();
        Ok(Some(ResolvedAssets {
            skeleton,
            pages,
            db_key,
            atlas_key,
        }))
    }
}

pub(crate) fn sync_textures(
    mut runtime: NonSendMut<DragonBonesRuntime>,
    images: Option<Res<Assets<Image>>>,
    server: Res<AssetServer>,
    mut failed: MessageWriter<DragonBonesLoadFailedEvent>,
    mut query: Query<(Entity, &DragonBonesInstance, &mut DragonBonesTextureStatus)>,
) {
    for (entity, instance, mut status) in &mut query {
        let Some(binding) = runtime
            .bindings
            .get_mut(&instance.armature)
            .filter(|b| b.root == entity)
        else {
            continue;
        };
        if binding.textures_dirty || status.is_added() {
            status.register(binding);
            binding.textures_dirty = false;
        }
        let mut changed = false;
        for page in &mut status.bypass_change_detection().pages {
            let state = if images
                .as_ref()
                .is_some_and(|assets| assets.contains(page.image))
            {
                DragonBonesTextureState::Ready
            } else {
                match server.get_load_state(page.image) {
                    Some(LoadState::Failed(error)) => {
                        if matches!(page.state, DragonBonesTextureState::Failed { .. }) {
                            continue;
                        }
                        let message =
                            format!("atlas page {} image {:?}: {error}", page.page, page.image);
                        failed.write(DragonBonesLoadFailedEvent {
                            entity,
                            kind: DragonBonesLoadErrorKind::Texture {
                                page: page.page,
                                image: page.image,
                            },
                            message: message.clone(),
                        });
                        DragonBonesTextureState::Failed { message }
                    }
                    Some(LoadState::Loading) => DragonBonesTextureState::Loading,
                    _ => DragonBonesTextureState::Untracked,
                }
            };
            if page.state != state {
                page.state = state;
                changed = true;
            }
        }
        if changed {
            status.set_changed();
        }
    }
}
