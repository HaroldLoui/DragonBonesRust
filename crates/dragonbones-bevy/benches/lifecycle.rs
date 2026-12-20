//! Separate entity mutations from the adapter schedules that follow them.
//! cargo bench -p dragonbones-bevy --bench lifecycle
#[path = "../tests/common/child_rig.rs"]
mod child_rig;

use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use dragonbones_bevy::{DragonBonesMaterial, DragonBonesPlugin, DragonBonesRuntime};
use std::time::Instant;

// Parent placeholders stay private, child images may share one asset.
fn mesh_count(pairs: usize, share: bool) -> usize {
    pairs
        + if share {
            usize::from(pairs != 0)
        } else {
            pairs
        }
}

fn measure(pairs: usize, removed: usize, share: bool) {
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
    assert_eq!(meshes, mesh_count(pairs, share));
    assert_eq!(
        app.world()
            .get_non_send::<DragonBonesRuntime>()
            .unwrap()
            .bound_armature_count(),
        pairs * 2
    );
    app.update();
    let start = Instant::now();
    for entity in roots.into_iter().take(removed) {
        app.world_mut().entity_mut(entity).despawn();
    }
    let despawn = start.elapsed().as_nanos();
    let start = Instant::now();
    app.world_mut().run_schedule(Update);
    let cleanup = start.elapsed().as_nanos();
    let runtime = app.world().get_non_send::<DragonBonesRuntime>().unwrap();
    let remaining = pairs - removed;
    assert_eq!(runtime.bound_armature_count(), remaining * 2);
    assert_eq!(
        runtime.factory.armatures.iter().flatten().count(),
        remaining * 2
    );
    assert_eq!(
        app.world().resource::<Assets<Mesh>>().len(),
        mesh_count(remaining, share)
    );
    assert_eq!(
        app.world().resource::<Assets<DragonBonesMaterial>>().len(),
        usize::from(remaining != 0)
    );
    println!("{pairs},{removed},{share},{meshes},{spawn},{setup},{despawn},{cleanup}");
}

fn main() {
    println!("pairs,removed,share,meshes,spawn_ns,first_update_ns,despawn_ns,cleanup_update_ns");
    for pairs in [100, 500, 1000, 2000, 4000] {
        for share in [false, true] {
            if pairs == 1000 {
                for removed in [1, 4, 16, 128] {
                    measure(pairs, removed, share);
                }
            }
            measure(pairs, pairs, share);
        }
    }
}
