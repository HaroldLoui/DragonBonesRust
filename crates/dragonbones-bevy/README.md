# dragonbones-bevy

Bevy 0.20 adapter for `dragonbones-core`.

## Usage

Start with the [playable example](https://github.com/HaroldLoui/DragonBonesRust/blob/main/crates/dragonbones-game/README.md). Its only direct
dependencies are `bevy` and `dragonbones-bevy`. The prelude exports the gameplay
API, including the command and loading errors, `DragonBonesFadeOutMode`,
`DragonBonesEventObject`, `ColorTransform` and the scheduling sets. Import
`SkeletonAssetLoader`, `AtlasAssetLoader`, `matrix_to_affine3a` and `slot_z`
from the crate root for lower-level integration.

```rust,no_run
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, DragonBonesPlugin))
        .add_systems(Startup, setup)
        .add_systems(Update, start_walking
            .after(DragonBonesSystems::Setup)
            .before(DragonBonesSystems::Advance))
        .add_systems(Update, report.after(DragonBonesSystems::Advance))
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(Camera2d);
    commands.spawn((
        DragonBonesArmature::new(
            assets.load("Dragon/Dragon_ske.json"),
            assets.load("Dragon/Dragon_tex.json"),
            "Dragon",
        ).with_animation("stand"),
        // DragonBones data uses a downward Y axis.
        Transform::from_scale(Vec3::new(0.75, -0.75, 1.0)),
    ));
}

fn start_walking(
    mut ready: MessageReader<DragonBonesReadyEvent>,
    mut player: MessageWriter<DragonBonesCommand>,
) {
    for rig in ready.read() {
        player.write(DragonBonesCommand::play_loop(rig.entity, "walk"));
    }
}

fn report(
    mut loads: MessageReader<DragonBonesLoadFailedEvent>,
    mut errors: MessageReader<DragonBonesCommandError>,
) {
    for error in loads.read() {
        warn!("{:?} {:?} {}", error.entity, error.kind, error.message);
    }
    for error in errors.read() {
        warn!("{:?} {:?} {}", error.armature, error.kind, error.message);
    }
}
```

This snippet assumes the example Dragon assets are in your application's
asset directory. The demo and game set their own asset directories.

## Loading, failures and frame order

Spawn one `DragonBonesArmature` per character. The JSON loaders accept
`_ske.json` and `_tex.json` and resolve the PNG relative to the atlas's
`imagePath`. Add `DragonBonesExtraAtlases(vec![...])` for multiple pages.
The primary page is 0, followed by unique extra handles in request order.
A request without an initial animation plays the authored default if one
exists. A static armature with no animations is valid.

| Read or write | Schedule |
|---|---|
| Despawn an old root before rebuilding | `Update` before `DragonBonesSystems::Cleanup` |
| Read readiness and send commands for this frame | `Update` after `Setup` and before `Advance` |
| Read errors, animation messages and current snapshots | `Update` after `Advance` |
| Query bones, logical slots, meshes and hit boxes | `PostUpdate` after `SyncTransforms` |
| Read the current weapon or effect attachment | `PostUpdate` after `SyncAttachments` |

All sets in the table belong to `DragonBonesSystems`. A command sent after
`Advance` is processed on the next update. Commands consumed before the
instance is ready fail immediately. They are never replayed after a rebuild.

- `DragonBonesArmatureState.phase` tracks `WaitingForAssets`, `Ready` or
  `Failed { message }`. A request produces one `DragonBonesReadyEvent` on
  successful assembly. Changing its fields after assembly has no effect.
- `DragonBonesLoadFailedEvent.kind` identifies the skeleton, atlas page,
  missing armature or initial clip, clock or build failure. A managed asset
  with a confirmed failure leaves the waiting phase. A manually injected
  handle can remain pending until its value appears in `Assets`.
- An unchanged failure is reported once. Correct the request or insert
  `DragonBonesRetry` on its entity to retry. The marker is consumed during
  setup and reloads failed paths. Each new attempt can send a fresh failure.
  A working instance keeps its identity.
- `Ready` means commands are accepted. `DragonBonesTextureStatus` reports
  availability of all registered images in the main world, independent of
  GPU upload. Its `pages()` expose the registration key, zero-based page,
  image ID and `Ready`, `Loading`, `Failed` or `Untracked`. Missing PNGs send
  a `Texture { page, image }` failure without tearing down the character.
  Use `is_ready()` to wait for every image, including imported skins.
- Handle `DragonBonesCommandError.kind` for recovery. `NotReady` and
  `BuildFailed` distinguish assembly states. `NotArmature`, `EntityNotFound`
  and `StaleInstance` identify invalid targets. Missing names, expired
  playback IDs, invalid numbers, unsupported displays and locked cache rates
  have their own categories. The `message` field is intended for diagnostics.

## Playback and events

| Command | Result |
|---|---|
| `play(root, name)` | Use the selected clip's authored count, normally 1 if omitted |
| `play_default(root)` | Start the authored default clip |
| `play_loop(root, name)` | Loop indefinitely |
| `play_once(root, name)` | Play one pass |
| `play_times(root, name, n)` | Negative inherits the authored count, zero loops, positive plays N times |
| `set_loop(root, n)` | Apply the same rule to every live state, resolving each source independently |

Zero-frame clips always play once. Changing the count does not restart a
completed clip. Start a new playback to replay it. `pause` sets state speeds
to zero while fades and child clocks can continue. `resume` restores desired
speeds, including overrides set during pause. `stop` stops the playheads.
`set_speed` sets an armature-wide speed and clears per-state overrides.

Every built root and child has a `DragonBonesAnimationStatus`. Its `current()`
returns the latest live top-level state by start time, also targeted by
`seek` and `seek_progress`. Use `states()` for blend order, `state(id)` for
one playback, or `in_layer` and `in_group` for subsets. A row exposes times in
seconds, completed passes, configured count, layer, group, weight, fade progress,
pause, stop, completion and desired/effective speeds. `is_playing(name)` checks
whether any matching playhead advances, including reverse playback.
`progress()` is per pass and wraps on loops. A static armature has no current
state, zero progress and no completion. A completed zero-duration clip reports
progress 1. A paused state retains its progress.

`DragonBonesEvent` retains the Core index and complete event payload. The
emitting `entity` may be a nested armature. Use `root_entity` for the character,
`animation` for the clip, `event.name` for a marker such as `pulse` and
`state_id` for one particular playback. The source fields `animation` and
`state_id` are optional. A queued event keeps its original
identity through fade-out, replay and destruction. To apply an action only to
a still-live state, check the current ECS snapshot.

```rust,no_run
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn release_weapon(
    mut events: MessageReader<DragonBonesEvent>,
    actors: Query<&DragonBonesAnimationStatus>,
    mut player: MessageWriter<DragonBonesCommand>,
) {
    for event in events.read() {
        if event.event_type() != DragonBonesEventObject::COMPLETE
            || event.animation.as_deref() != Some("fire")
        {
            continue;
        }
        let Some(id) = event.state_id else { continue };
        if let Ok(actor) = actors.get(event.entity)
            && actor.state(id).is_some_and(|s| !s.fading_out)
        {
            player.write(DragonBonesCommand::fade_out_for(event.entity, id, 0.04));
        }
    }
}
```

### Mixing and targeted controls

Start an overlay on entry to its gameplay state. In Signal Yard the arm
subtree fires on layer 1 while leg animations continue on layer 0.

```rust
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn fire(root: Entity) -> DragonBonesCommand {
    DragonBonesCommand::play_config(
        root,
        DragonBonesPlayConfig::new("fire")
            .with_play_times(1)
            .with_layer(1)
            .with_group("weapon")
            .with_fade_out_mode(DragonBonesFadeOutMode::SameLayer)
            .with_bone_mask("arm", true)
            .with_reset_to_pose(false)
            .with_display_control(false),
    )
}
```

The default fade-out mode is `All`. Use `SameLayer`, `SameGroup` or
`SameLayerAndGroup` for selective replacement. `Single` reuses a matching
live clip on that layer without applying new start options. Weights are in `0..=1`. An empty mask admits all
bones. The recursive flag includes descendants. `with_additive` forwards
Core's flag and excludes the pose cache. The reference-compatible Core
currently has no separate additive transform calculation.

Use `DragonBonesTarget::Layer(i)`, `DragonBonesTarget::Group(name)` or a
`DragonBonesStateId` with `set_speed_for`, `set_weight`, `fade_out_for`,
`add_bone_mask`, `remove_bone_mask`, `clear_bone_mask` or `control`. Use
`seek_state` to disambiguate two playbacks of the same clip. An empty
selection reports `StateNotFound`. The existing `set_layer`, `set_group`,
`set_loop` and `fade_out` still affect every active state. An explicit
`with_time_scale` on an `All` switch sets the armature speed. A selective
overlay keeps its own override. See [integration tests](https://github.com/HaroldLoui/DragonBonesRust/blob/main/crates/dragonbones-bevy/tests/public_api.rs).

## World queries and attachments

`DragonBonesQuery` is a read-only system parameter that accesses the main-thread
runtime internally. Use a regular `Query<&DragonBonesAnimationStatus>` when
you only need playback information.

```rust,no_run
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn pick(db: DragonBonesQuery, root: Entity, cursor: Vec2)
    -> Result<Option<Entity>, DragonBonesQueryError>
{
    db.hit_point(root, cursor)
}

fn attach(commands: &mut Commands, root: Entity) {
    commands.spawn(DragonBonesBoneAttachment {
        root,
        bone: "muzzle".into(),
        offset: Transform::from_xyz(0., 0., 1.),
    });
}
```

- `bone_world_transform` and `slot_world_transform` return full affine
  matrices, preserving reflection and shear. Logical transforms include the
  actual root world transform and omit the slot's draw-rank offset.
  `slot_render_transform` includes the mesh's sort depth. A skinned mesh
  already stores vertices in armature space, so its matrix can differ from
  its logical anchor. `slots` iterates in current draw order. Use `slot_entity`
  for name lookup, since `DragonBonesInstance.slots` records assembly order.
- `armature_to_world` and `world_to_armature` operate on projected XY.
  `contains_point` gives a boolean and `hit_point` returns the frontmost slot.
  `intersects_segment` returns the nearest contact, its slot entity, world
  point, fraction and optional world normal. Ties prefer the frontmost slot.
  Starting inside or on the boundary gives fraction zero and no normal.
  A zero-length segment tests a point. Only authored rectangles, ellipses
  and polygons participate. Hidden roots, bones and logical slots are
  skipped. A non-rendering bounding box still participates. Query child
  armatures using their own entities. A miss returns `Ok(None)`, while stale
  bindings, invalid bounds or a noninvertible transform return an error.
- Attachments live outside the Bevy parent hierarchy. Read
  `DragonBonesAttachmentStatus` alongside `GlobalTransform`. An attachment
  with `MissingRoot` or `MissingBone` stays alive at its previous transform
  until the target resolves again. Hide or despawn it if appropriate.
- Add `DragonBonesDebugPlugin` after `DefaultPlugins` and `DragonBonesPlugin`
  to draw bones, slots and bounds. Toggle `DragonBonesDebugConfig` at runtime.
  The regular plugin installs no debug UI or gizmo drawing systems.

## Animation cache and content changes

`set_cache_frame_rate(root, hz)` requests a pose cache in Core. The first
positive rate is fixed for that armature. An equal request is harmless.
A later request for another rate or zero reports `CacheRateLocked`. The
factory propagates the setting to current child displays and remembers the
effective rate for future builds of the same data name and armature name.
Read `cache_frame_rate()`, `uses_cache()` and `cache_frame_index()` on
`DragonBonesAnimationStatus`. A sampled frame includes first-time population.
Blending, masks, fractional weights and other partial poses bypass the
cache. Terminal passes can hold the last key while loops tween back to the
first one. Core keeps independent rows for that choice and the two armature
flip flags. Each clip allocates rows on demand for up to eight combinations.
Flipping a Bevy root transform does not require an extra pose table. Mesh
sharing and clean-pose skipping have their own switches below.

- `replace_skin` and `replace_skin_from` change a single character. Cross-data
  imports take a source armature, skin, skeleton handle and ordered atlas
  handles. Source pages must cover the selected and fallback textures.
  Registrations live until the target is disposed. `replace_display` chooses
  a named display from the default skin. `clear_display` clears a slot.
  A subsequent skin change clears old overrides in the slots it replaces.
  Read `slot.current_display_name()` for the active override and
  `slot.display_name(index)` for the authored entry at a given index.
  Live child-armature replacements are unsupported. Use `set_slot_visible`
  to hide a child or let the authored display timeline switch it.
- `replace_atlas` changes a page for all users of the same registration,
  including nested armatures, imported skins and later builds while the
  registration is retained. The key uses the skeleton and ordered unique
  atlas handles. Referenced textures, including inactive frames, are
  checked before committing the replacement.
- `set_slot_tint`, `set_slot_visible`, `set_armature_alpha` and `set_flip`
  change visual properties. See the [game](https://github.com/HaroldLoui/DragonBonesRust/blob/main/crates/dragonbones-game/src/level.rs)
  and [multi-page tests](https://github.com/HaroldLoui/DragonBonesRust/blob/main/crates/dragonbones-bevy/tests/multi_atlas.rs).

## Rendering details

Core computes slot matrices, including inheritance, constraints and Surface
sampling. The adapter writes them directly into Bevy's `GlobalTransform`, after transform
propagation and before visibility checks. Image slots support pivots, trimming
and rotated regions. A rotated region swaps the stored content dimensions
and maps UVs to `(1 - v, u)` for images and meshes. Non-skinned meshes use
local vertices. Weighted meshes apply FFD per influence in armature space.
Surface meshes apply deformation before evaluating the Surface per vertex.

Slots are children of the request entity. A child armature is nested under
its presenting slot and marked with `DragonBonesChildArmature`. Only the
selected display is visible. Independently despawning a child releases its
render resources, but Core retains ownership until the parent is disposed.
The child is recreated when the parent is rebuilt. The root's `Visibility`
controls its subtree. `DragonBonesSorting::armature_z_step` adds a depth
offset per top-level armature and each slot adds `draw_rank * 0.001`.
The [schedule tests](https://github.com/HaroldLoui/DragonBonesRust/blob/main/crates/dragonbones-bevy/tests/schedule.rs) cover transform propagation and
the [GPU test](https://github.com/HaroldLoui/DragonBonesRust/blob/main/crates/dragonbones-bevy/tests/render_gpu.rs) checks ordering and mesh changes.

## Lifecycle: despawn → dispose

`DragonBonesPlugin` records an `ArmatureBinding` (root entity, slot entities,
mesh handles, atlas image, factory cache keys) for every built armature. A
`RemovedComponents<DragonBonesInstance>` system in `DragonBonesSystems::Cleanup`
runs before setup and advance. When a root disappears, the system takes
the following steps.

1. Release each slot mesh and remove the asset when the last slot exits.
2. Release each shared material key once per armature and remove the
   asset when the last armature exits.
3. Decrement the factory's `data_map` and `atlas_map` reference counts and
   remove the entries with the last armature.
4. Call `BaseFactory::dispose_armature`. Core runs `on_clear` at the
   start of `advance_time` later in the same frame.

For bulk removals the cleanup system builds a temporary lookup of roots and
direct children. It checks each binding again before releasing it, so removing
a parent and its descendants together releases their assets once. Sparse
removals use the existing binding table directly.

## Optional image mesh sharing

Sharing is off by default. Enable it after adding the plugin and before
building the armatures that should share image quads.

```rust
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn enable_sharing(app: &mut App) {
    app.world_mut()
        .get_non_send_mut::<DragonBonesRuntime>()
        .unwrap()
        .share_image_meshes = true;
}
```

The choice applies to new roots and their children. Identical atlas image,
local positions, UVs, linear vertex color and additive color offset allow slots
to share one mesh. Transforms, visibility and sorting remain independent.
Compatible adjacent draws can batch. Separate depth ranges may still split
those batches. Empty displays and all mesh displays stay private.

A tint, color offset, global alpha or display write makes that slot private
until teardown.
Switching the flag off only affects future builds. To disable sharing for
existing instances, turn it off and rebuild their roots. Keep it off if game
code edits `Assets<Mesh>` directly, since those writes affect every slot
that references the asset. If a slot handle is replaced or its asset is
removed, the adapter rebuilds a private mesh from the current display.

## Materials, per-slot color and blend modes

Slots need a per-slot tint, additive color offset, blend mode and (for
multi-atlas rigs) atlas page. The adapter creates **one shared
`DragonBonesMaterial` per `(atlas page image, blend mode)`** (`src/material.rs`),
bakes the DragonBones color multiplier + global alpha into
`Mesh::ATTRIBUTE_COLOR`, and bakes the additive color offset into the custom
vertex attribute `ATTRIBUTE_COLOR_OFFSET` (`Float32x4`). Slots with non-zero
color offsets (such as hit-flash effects) continue sharing the same material
and bind group without allocating per-slot materials.

`DragonBonesMaterial` is a small custom `Material2d`:

- its material bindings are only the atlas page texture and sampler;
- the blend mode is forwarded through `#[bind_group_data(DragonBonesBlend)]`, so
  Bevy compiles one pipeline per blend mode and every slot sharing
  `(image, blend)` shares one material asset and bind group;
- `specialize` binds `ATTRIBUTE_COLOR_OFFSET` at shader location 5 and replaces
  the color target's blend state: Normal `SrcAlpha/OneMinusSrcAlpha`, Add
  `SrcAlpha/One`, Multiply `Dst/OneMinusSrcAlpha`, Screen `One/OneMinusSrc`
  (all `BlendOperation::Add`, alpha component always `OVER`);
- the vertex and fragment shaders (`src/dragonbones_material.wesl`) forward the
  per-vertex color offset, sample the atlas, multiply by the vertex color, add
  `color_offset` clamped to `[0, 1]`, then mirror `ColorMaterial`'s
  output/tonemapping tail.

Notes:

- Overlay / Darken / Lighten / HardLight / Difference / Subtract / … need reads
  of the render target inside the shader. They currently fall back to Normal
  (the pre-blend-mode behaviour); a shader-based path is a follow-up.
- The blend factors are the straight-alpha form used by Bevy's 2D pipeline.
  Normal and Add are exact; Multiply/Screen match a premultiplied reference
  (Pixi) only where the slot is fully opaque, so soft alpha edges of those slots
  are approximate until a premultiplied shader path lands.
- A runtime blend-mode change (slot timeline) swaps the slot's material handle;
  the armature keeps each `(image, blend)` reference it ever acquired until
  disposal, which keeps the cache refcounts strictly balanced.

## Armature-level dirty check

With `skip_clean_armatures` enabled, the adapter compares the effective root
transform, visibility and pose hash against the last sync. The hash covers
draw order, transforms, display revisions, colors, blending, deform data and
surface lattice vertices. Atlas commands invalidate affected bindings when a
new bitmap uses the same layout. A depth change also marks the slot's
`Mesh2d` as changed so Bevy 0.20 refreshes its retained transparent sort key.

If only the root transform, sorting or visibility changes, the adapter still
restores the slot transforms after Bevy propagation and updates visibility.
It keeps the existing meshes and materials, including skinned vertices in
armature space. This applies to any unchanged pose, including a repeated
animation cache sample. A paused character can still receive a new pose and
trigger a complete update. Tint changes reuse the vertex color buffer once
the slot has a private mesh.

The adapter resolves child roots each frame, reusing the link list and clearing
only the arena indices touched last frame. Clean slots still check for
binding changes and missing meshes. Bone attachments still sync. Setting
`skip_clean_armatures` to `false` skips hashing and forces a complete sync.
Turning it back on starts with one complete sync.

```rust
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn force_full_sync(app: &mut App) {
    app.insert_resource(DragonBonesSyncConfig {
        skip_clean_armatures: false,
    });
}
```

The sync benchmarks include idle and animated rigs, 16-level hierarchies
and a scene reduced from 1,024 parent-child pairs to one pair.

```text
cargo bench -p dragonbones-bevy
```

## Advanced access and compatibility

`DragonBonesRuntime.factory` remains available for advanced inspection.
Building, detaching or disposing an adapter-owned armature directly through
the factory can bypass ECS ownership and resource cleanup. Use command
messages, read-only queries and root despawn for normal gameplay. Public
message/config fields and action variants may grow between releases; prefer
constructors and wildcard arms over exhaustive struct literals or matches.

## Not yet implemented

- A general-purpose animation state machine. The playable example keeps its transition priorities in game code.
- Shader-based blend modes (Overlay / Darken / Lighten / HardLight / …); they
  currently fall back to Normal.
- Per-slot dirty flags within animated armatures. The sync pass still checks
  every slot of a changing pose.

## Test coverage limits

The default suite covers the ECS, asset loaders, commands and lifecycle
without a GPU. On a machine with a graphics adapter, run the optional
offscreen test to verify pixel colors after sorting, visibility changes,
culling and animated mesh updates. It also checks release of the armature
tree, meshes and materials. It compares pixels with sharing off and on,
including a first-frame display switch and recovery from a removed mesh.
It exercises the normal blend mode.

```text
cargo test --locked -p dragonbones-bevy --test render_gpu -- --ignored
```

The release example reports visible slots, mesh count, transparent batches
and frame times. Run it with and without `--share`. Add `--bands` for a
separate root depth per character. Use `--move` for moving roots and
`--pause` to pause playback after setup. The lifecycle bench reports spawn,
initial update, despawn and cleanup separately for partial and full removal.

```text
cargo run --release -p dragonbones-bevy --example mesh_sharing -- Dragon --share
cargo run --release -p dragonbones-bevy --example mesh_sharing -- Rooster --share --move --pause
cargo bench -p dragonbones-bevy --bench lifecycle
```

## Demo

`crates/dragonbones-demo` scans `assets/` at startup and loads the selected
rig. Use the CLI to pick the initial rig or list the available entries.

```text
cargo run -p dragonbones-demo                     # first rig in load order
cargo run -p dragonbones-demo -- PlantAnimate     # start on the given rig
cargo run -p dragonbones-demo -- --list           # list rigs in load order
```

While the demo runs:

- click the buttons in the right-hand panel to switch rigs
- click an animation in the left-hand list to play it
- use the control bar to pause/resume, change speed (0.125x-8x), toggle loop,
  toggle bones, slots and bounds, or spawn 8 extra instances for a quick stress check
- click anywhere on the timeline to seek to that time (stays paused when paused)
- keyboard: `Space` pause, `[`/`]` speed, `L` loop, `F1` gizmos, `M` stress,
  `F2` display, `F3` flash, `Up`/`Down` rigs, `1`-`9` and `Left`/`Right` animations

The animation names and the rig list are read from each rig's skeleton JSON;
discovery order is the directory-name order (case-insensitive).
