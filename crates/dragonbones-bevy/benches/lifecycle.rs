//! Separate entity mutations from the adapter schedules that follow them.
//! cargo bench -p dragonbones-bevy --bench lifecycle
#[path = "../tests/common/child_rig.rs"]
mod child_rig;

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use dragonbones_bevy::{DragonBonesMaterial, DragonBonesPlugin, DragonBonesRuntime};
use std::time::Instant;

fn measure(pairs: usize, share: bool) {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(AssetPlugin::default())
        .add_plugins(DragonBonesPlugin);
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = share;
    let request = child_rig::install(&mut app, &child_rig::chain(2));
    for _ in 0..3 {
        app.update();
    }
    let start = Instant::now();
    let roots: Vec<_> = (0..pairs)
        .map(|_| app.world_mut().spawn(request.clone()).id())
        .collect();
    let spawn = start.elapsed().as_nanos();
    let start = Instant::now();
    app.update();
    let setup = start.elapsed().as_nanos();
    let meshes = app.world().resource::<Assets<Mesh>>().len();
    // Parent placeholders stay private, child images may share one asset.
    assert_eq!(meshes, pairs + if share { 1 } else { pairs });
    assert_eq!(
        app.world()
            .get_non_send::<DragonBonesRuntime>()
            .unwrap()
            .bound_armature_count(),
        pairs * 2
    );
    app.update();
    let start = Instant::now();
    for entity in roots {
        app.world_mut().entity_mut(entity).despawn();
    }
    let despawn = start.elapsed().as_nanos();
    let start = Instant::now();
    app.world_mut().run_schedule(Update);
    let cleanup = start.elapsed().as_nanos();
    let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
    assert_eq!(runtime.bound_armature_count(), 0);
    assert!(runtime.factory.armatures.iter().all(Option::is_none));
    assert!(app.world().resource::<Assets<Mesh>>().is_empty());
    assert!(
        app.world()
            .resource::<Assets<DragonBonesMaterial>>()
            .is_empty()
    );
    println!("{pairs},{share},{meshes},{spawn},{setup},{despawn},{cleanup}");
}

fn main() {
    println!("pairs,share,meshes,spawn_ns,first_update_ns,despawn_ns,cleanup_update_ns");
    for pairs in [100, 500, 1000, 2000, 4000] {
        for share in [false, true] {
            measure(pairs, share);
        }
    }
}
