//! Integration tests for the one-shot `DragonBonesArmature` build request.
//!
//! The adapter reports the request phase through `DragonBonesArmatureState`,
//! rolls back factory registrations when building fails, and ignores field
//! changes after the armature was built (animation switching goes through
//! `DragonBonesCommand`).

use std::sync::Arc;

use bevy::asset::{AssetApp, AssetPlugin};
use bevy::prelude::*;
use dragonbones_bevy::{
    AtlasAsset, DragonBonesArmature, DragonBonesArmaturePhase, DragonBonesArmatureState,
    DragonBonesInstance, DragonBonesPlugin, SkeletonAsset,
};
use dragonbones_core::model::TextureAtlasData;
use dragonbones_core::parser::ObjectDataParser;
use serde_json::Value;
use std::path::PathBuf;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .init_asset::<Mesh>()
        .add_plugins(DragonBonesPlugin);
    app
}

fn install_dragon_assets(app: &mut App) -> (Handle<SkeletonAsset>, Handle<AtlasAsset>) {
    let dir = assets_dir();
    let skeleton_json: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("Dragon/Dragon_ske.json")).expect("read skeleton"),
    )
    .expect("parse skeleton");
    let atlas_json: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("Dragon/Dragon_tex.json")).expect("read atlas"),
    )
    .expect("parse atlas");

    let mut parser = ObjectDataParser::default();
    let data = parser
        .parse_dragon_bones_data(&skeleton_json, 1.0)
        .expect("parse dragon bones data");
    let mut atlas_data = TextureAtlasData::default();
    assert!(parser.parse_texture_atlas_data(&atlas_json, &mut atlas_data, 1.0));

    let skeleton = app
        .world_mut()
        .resource_mut::<Assets<SkeletonAsset>>()
        .add(SkeletonAsset {
            data: Arc::new(data),
        });
    let atlas = app
        .world_mut()
        .resource_mut::<Assets<AtlasAsset>>()
        .add(AtlasAsset {
            data: atlas_data,
            texture: Handle::default(),
        });
    (skeleton, atlas)
}

fn spawn_request(
    app: &mut App,
    skeleton: Handle<SkeletonAsset>,
    atlas: Handle<AtlasAsset>,
    armature_name: &str,
) -> Entity {
    app.world_mut()
        .spawn(DragonBonesArmature {
            skeleton,
            atlas,
            armature_name: armature_name.to_owned(),
            animation: Some("stand".to_owned()),
        })
        .id()
}

fn state(app: &App, root: Entity) -> Option<DragonBonesArmatureState> {
    app.world().get::<DragonBonesArmatureState>(root).cloned()
}

#[test]
fn missing_assets_keep_the_request_waiting_then_build_it() {
    let mut app = test_app();
    let root = spawn_request(&mut app, Handle::default(), Handle::default(), "Dragon");
    app.update();

    let waiting = state(&app, root).expect("state component");
    assert_eq!(waiting.phase, DragonBonesArmaturePhase::WaitingForAssets);
    assert!(
        app.world().get::<DragonBonesInstance>(root).is_none(),
        "no instance is built while assets are missing"
    );

    // "Loading" finishes: swap in the real assets.
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    app.world_mut()
        .entity_mut(root)
        .insert(DragonBonesArmature {
            skeleton,
            atlas,
            armature_name: "Dragon".to_owned(),
            animation: Some("stand".to_owned()),
        });
    app.update();

    let ready = state(&app, root).expect("state component");
    assert_eq!(ready.phase, DragonBonesArmaturePhase::Ready);
    assert!(app.world().get::<DragonBonesInstance>(root).is_some());
}

#[test]
fn failed_build_reports_failure_and_rolls_back_registrations() {
    let mut app = test_app();
    app.world_mut()
        .get_non_send_mut::<dragonbones_bevy::DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = true;
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_request(&mut app, skeleton, atlas, "NoSuchArmature");
    app.update();

    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
    let failed = state(&app, root).expect("state component");
    assert!(
        matches!(&failed.phase, DragonBonesArmaturePhase::Failed { message } if message.contains("NoSuchArmature")),
        "unexpected phase: {:?}",
        failed.phase
    );
    assert!(app.world().get::<DragonBonesInstance>(root).is_none());
    let runtime = app
        .world()
        .get_non_send::<dragonbones_bevy::DragonBonesRuntime>()
        .expect("runtime resource");
    assert!(
        runtime.factory.data_map.is_empty(),
        "failed build must not leak the skeleton registration"
    );
    assert!(
        runtime.factory.atlas_map.is_empty(),
        "failed build must not leak the atlas registration"
    );
}

#[test]
fn changing_the_request_after_build_is_ignored() {
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_request(&mut app, skeleton, atlas, "Dragon");
    app.update();
    let armature = app
        .world()
        .get::<DragonBonesInstance>(root)
        .expect("instance")
        .armature;
    let hash_before = state(&app, root).expect("state").request_hash;

    // Change the animation field; the built armature must stay untouched.
    let (skeleton, atlas) = {
        let request = app
            .world()
            .get::<DragonBonesArmature>(root)
            .expect("request");
        (request.skeleton.clone(), request.atlas.clone())
    };
    app.world_mut()
        .entity_mut(root)
        .insert(DragonBonesArmature {
            skeleton,
            atlas,
            armature_name: "Dragon".to_owned(),
            animation: Some("walk".to_owned()),
        });
    app.update();

    let after = state(&app, root).expect("state");
    assert_eq!(after.phase, DragonBonesArmaturePhase::Ready);
    assert_ne!(
        after.request_hash, hash_before,
        "the ignored request change is recorded so it is only warned about once"
    );
    assert_eq!(
        app.world()
            .get::<DragonBonesInstance>(root)
            .expect("instance")
            .armature,
        armature,
        "the existing armature is not rebuilt"
    );
}

// MinimalPlugins can retain messages across several app updates until
// FixedUpdate runs. Drain each batch once, as a real MessageReader would.
fn take_messages<M: Message>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

#[test]
fn invalid_initial_clip_fails_once_and_corrected_request_can_recover() {
    use dragonbones_bevy::prelude::*;
    let mut app = test_app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let root = spawn_request(&mut app, skeleton, atlas, "Dragon");
    app.world_mut()
        .get_mut::<DragonBonesArmature>(root)
        .unwrap()
        .animation = Some("typo".into());
    app.world_mut()
        .write_message(DragonBonesCommand::play_loop(root, "walk"));
    app.update();
    let failures = take_messages::<DragonBonesLoadFailedEvent>(&mut app);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].entity, root);
    assert_eq!(
        failures[0].kind,
        DragonBonesLoadErrorKind::AnimationNotFound
    );
    assert_eq!(
        take_messages::<DragonBonesCommandError>(&mut app)[0].kind,
        DragonBonesCommandErrorKind::BuildFailed
    );
    assert!(take_messages::<DragonBonesReadyEvent>(&mut app).is_empty());
    let runtime = app
        .world()
        .get_non_send::<dragonbones_bevy::DragonBonesRuntime>()
        .unwrap();
    assert_eq!(runtime.bound_armature_count(), 0);
    assert!(runtime.factory.armatures.iter().all(Option::is_none));
    assert!(runtime.factory.data_map.is_empty() && runtime.factory.atlas_map.is_empty());
    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
    assert!(
        app.world()
            .resource::<Assets<DragonBonesMaterial>>()
            .is_empty()
    );
    app.update();
    assert!(take_messages::<DragonBonesLoadFailedEvent>(&mut app).is_empty());
    app.world_mut().entity_mut(root).insert(DragonBonesRetry);
    app.update();
    assert_eq!(
        take_messages::<DragonBonesLoadFailedEvent>(&mut app).len(),
        1
    );
    assert!(app.world().get::<DragonBonesRetry>(root).is_none());
    app.world_mut()
        .get_mut::<DragonBonesArmature>(root)
        .unwrap()
        .animation = Some("stand".into());
    app.update();
    let ready = take_messages::<DragonBonesReadyEvent>(&mut app);
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].entity, root);
    assert_eq!(
        app.world()
            .get::<DragonBonesAnimationStatus>(root)
            .unwrap()
            .animation_name(),
        Some("stand")
    );
    app.update();
    assert!(take_messages::<DragonBonesReadyEvent>(&mut app).is_empty());
}

#[test]
fn commands_distinguish_waiting_unrelated_and_despawned_entities() {
    use DragonBonesCommandErrorKind as Kind;
    use dragonbones_bevy::prelude::*;
    let mut app = test_app();
    let waiting = spawn_request(&mut app, Handle::default(), Handle::default(), "Dragon");
    let other = app.world_mut().spawn_empty().id();
    let gone = app.world_mut().spawn_empty().id();
    app.world_mut().entity_mut(gone).despawn();
    for entity in [waiting, other, gone] {
        app.world_mut()
            .write_message(DragonBonesCommand::play(entity, "walk"));
    }
    app.update();
    let actual: Vec<_> = take_messages::<DragonBonesCommandError>(&mut app)
        .iter()
        .map(|e| (e.armature, e.kind))
        .collect();
    assert_eq!(
        actual,
        [
            (waiting, Kind::NotReady),
            (other, Kind::NotArmature),
            (gone, Kind::EntityNotFound)
        ]
    );
    app.world_mut().entity_mut(waiting).despawn();
    app.update();
    assert!(take_messages::<DragonBonesReadyEvent>(&mut app).is_empty());
    assert!(take_messages::<DragonBonesCommandError>(&mut app).is_empty());
}

/// A private directory for each real asset-server test. Missing files and
/// retries must not depend on the host project or on test execution order.
struct TempAssets(PathBuf);

impl TempAssets {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "db-bevy-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn app(&self) -> App {
        use bevy::image::{CompressedImageFormats, ImageLoader};
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin {
                file_path: self.0.to_string_lossy().into_owned(),
                ..default()
            })
            .init_asset::<Image>()
            .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
            .add_plugins(DragonBonesPlugin);
        app
    }
}

impl Drop for TempAssets {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn update_until(app: &mut App, done: impl Fn(&App) -> bool) {
    let start = std::time::Instant::now();
    loop {
        app.update();
        if done(app) {
            return;
        }
        assert!(start.elapsed().as_secs() < 10, "asset state did not change");
        std::thread::yield_now();
    }
}

#[test]
fn real_skeleton_errors_are_terminal_until_the_handle_recovers() {
    use dragonbones_bevy::prelude::*;
    for broken in [false, true] {
        let files = TempAssets::new("skeleton");
        let path = files.0.join("test_ske.json");
        if broken {
            std::fs::write(&path, "{").unwrap();
        }
        let mut app = files.app();
        let (_, atlas) = install_dragon_assets(&mut app);
        let skeleton = app.world().resource::<AssetServer>().load("test_ske.json");
        let root = spawn_request(&mut app, skeleton, atlas, "Dragon");
        update_until(&mut app, |app| {
            !app.world()
                .resource::<Messages<DragonBonesLoadFailedEvent>>()
                .is_empty()
        });
        let error = take_messages::<DragonBonesLoadFailedEvent>(&mut app)
            .pop()
            .unwrap();
        assert_eq!(error.kind, DragonBonesLoadErrorKind::Skeleton);
        assert!(matches!(
            state(&app, root).unwrap().phase,
            DragonBonesArmaturePhase::Failed { .. }
        ));
        app.update();
        assert!(take_messages::<DragonBonesLoadFailedEvent>(&mut app).is_empty());
        // A new attempt must leave the old failure state, including if
        // the path is still broken when the retry completes.
        app.world_mut().entity_mut(root).insert(DragonBonesRetry);
        app.update();
        assert_eq!(
            state(&app, root).unwrap().phase,
            DragonBonesArmaturePhase::WaitingForAssets
        );
        assert!(take_messages::<DragonBonesLoadFailedEvent>(&mut app).is_empty());
        update_until(&mut app, |app| {
            matches!(
                state(app, root).unwrap().phase,
                DragonBonesArmaturePhase::Failed { .. }
            )
        });
        assert_eq!(
            take_messages::<DragonBonesLoadFailedEvent>(&mut app).len(),
            1
        );
        std::fs::copy(assets_dir().join("Dragon/Dragon_ske.json"), &path).unwrap();
        app.world_mut().entity_mut(root).insert(DragonBonesRetry);
        update_until(&mut app, |app| {
            !app.world()
                .resource::<Messages<DragonBonesReadyEvent>>()
                .is_empty()
        });
        assert_eq!(
            take_messages::<DragonBonesReadyEvent>(&mut app)[0].entity,
            root
        );
        assert!(app.world().get::<DragonBonesInstance>(root).is_some());
    }
}

#[test]
fn extra_atlas_and_png_failures_report_the_exact_page_and_retry_independently() {
    use dragonbones_bevy::prelude::*;
    let files = TempAssets::new("page");
    let mut app = files.app();
    let (skeleton, atlas) = install_dragon_assets(&mut app);
    let extra = app.world().resource::<AssetServer>().load("extra_tex.json");
    let root = spawn_request(&mut app, skeleton, atlas, "Dragon");
    app.world_mut()
        .entity_mut(root)
        .insert(DragonBonesExtraAtlases(vec![extra]));
    update_until(&mut app, |app| {
        !app.world()
            .resource::<Messages<DragonBonesLoadFailedEvent>>()
            .is_empty()
    });
    assert_eq!(
        take_messages::<DragonBonesLoadFailedEvent>(&mut app)[0].kind,
        DragonBonesLoadErrorKind::Atlas { page: 1 }
    );
    assert!(app.world().get::<DragonBonesInstance>(root).is_none());

    std::fs::write(
        files.0.join("extra_tex.json"),
        r#"{"name":"Extra","imagePath":"missing.png","width":64,"height":64,"SubTexture":[]}"#,
    )
    .unwrap();
    app.world_mut().entity_mut(root).insert(DragonBonesRetry);
    update_until(&mut app, |app| {
        app.world()
            .resource::<Messages<DragonBonesLoadFailedEvent>>()
            .iter_current_update_messages()
            .any(|v| matches!(v.kind, DragonBonesLoadErrorKind::Texture { page: 1, .. }))
    });
    let failed = take_messages::<DragonBonesLoadFailedEvent>(&mut app);
    assert_eq!(
        failed
            .iter()
            .filter(|e| matches!(e.kind, DragonBonesLoadErrorKind::Texture { page: 1, .. }))
            .count(),
        1
    );
    take_messages::<DragonBonesReadyEvent>(&mut app);
    let status = app.world().get::<DragonBonesTextureStatus>(root).unwrap();
    assert_eq!(status.pages().len(), 2);
    assert!(matches!(
        status.pages()[1].state,
        DragonBonesTextureState::Failed { .. }
    ));
    assert_eq!(
        state(&app, root).unwrap().phase,
        DragonBonesArmaturePhase::Ready
    );
    let id = app
        .world()
        .get::<DragonBonesInstance>(root)
        .unwrap()
        .armature;
    app.world_mut()
        .write_message(DragonBonesCommand::play_loop(root, "walk"));
    app.update();
    assert_eq!(
        app.world()
            .get::<DragonBonesAnimationStatus>(root)
            .unwrap()
            .animation_name(),
        Some("walk")
    );
    assert!(take_messages::<DragonBonesLoadFailedEvent>(&mut app).is_empty());
    std::fs::copy(
        assets_dir().join("Dragon/Dragon_tex.png"),
        files.0.join("missing.png"),
    )
    .unwrap();
    app.world_mut().entity_mut(root).insert(DragonBonesRetry);
    update_until(&mut app, |app| {
        app.world()
            .get::<DragonBonesTextureStatus>(root)
            .unwrap()
            .pages()[1]
            .state
            == DragonBonesTextureState::Ready
    });
    assert_eq!(
        app.world()
            .get::<DragonBonesInstance>(root)
            .unwrap()
            .armature,
        id
    );
    assert!(take_messages::<DragonBonesReadyEvent>(&mut app).is_empty());
}
