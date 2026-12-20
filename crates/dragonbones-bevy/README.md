# dragonbones-bevy

Bevy 0.20 adapter for `dragonbones-core`.

The adapter uses the **B2** design from `docs/design/bevy_skew_transform.md`:

- `dragonbones-core` computes each slot's authoritative `global_transform_matrix`
  (including DragonBones inheritance, constraints and Surface sampling).
- The adapter converts that matrix to `Affine3A` and writes it directly into
  Bevy's `GlobalTransform` in `PostUpdate`, after Bevy's transform propagation
  and before visibility/rendering.
- Skew is therefore preserved exactly; no vertex baking is needed for image or
  bone-space mesh slots.

## Usage

```rust,no_run
use bevy::prelude::*;
use dragonbones_bevy::prelude::*;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins(DragonBonesPlugin)
        .add_systems(Startup, setup)
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(Camera2d);
    commands.spawn((
        DragonBonesArmature {
            skeleton: assets.load("Dragon/Dragon_ske.json"),
            atlas: assets.load("Dragon/Dragon_tex.json"),
            armature_name: "Dragon".to_owned(),
            animation: Some("stand".to_owned()),
        },
        // DragonBones data is y-down; flip once at the armature root.
        Transform::from_scale(Vec3::new(0.75, -0.75, 1.0)),
    ));
}
```

The entity carrying [`DragonBonesArmature`] is the armature root. Its `Transform`
is the armature's world placement; each slot is spawned as a child with a
`Mesh2d` + `MeshMaterial2d<DragonBonesMaterial>` and a `DragonBonesSlot` marker.

## Implemented (MVP)

- `_ske.json` / `_tex.json` asset loaders, with the atlas page image resolved
  relative to the atlas file (`imagePath`).
- Armature construction through `BaseFactory`, attached to the root clock.
- Direct `GlobalTransform` sync with `set_if_neq`.
- Image slots (atlas region + trim frame + pivot).
- Rotated atlas regions (`rotated: true`): the displayed content size swaps the
  stored region's width/height (matching TS `Slot.ts:422-424`) and UVs rotate
  with the region (`u' = 1 - v, v' = u`, matching the Phaser/Cocos adapters); the
  same mapping is used for mesh and skinned-mesh UVs.
- Non-skinned mesh slots, including FFD/deform vertex updates.
- Weighted/skinned mesh slots rebuilt in armature space every frame, including
  the slot's FFD deform applied per influence exactly like the reference adapters
  (`PixiSlot.ts:281-313`, including the per-influence deform cursor and the
  null-bone "consume nothing" quirk).
- Surface mesh displays: when the slot's parent bone is a Surface, vertices are
  warped per vertex by the Surface matrix in armature space (matching the
  reference adapters), with FFD deform applied first.
- Child-armature displays: each child armature gets a nested root entity under the
  slot entity that displays it; its world matrix is that slot's world matrix,
  visibility inherits through the parent chain, and it is released recursively
  when the parent root is despawned (`DragonBonesChildArmature` marks the nested
  root). Only the slot's *current* armature display is visible; switching the
  display index hides the previously selected child armature. A child root
  despawned on its own releases its subtree's GPU assets (with a warning) but is
  not respawned until the parent is rebuilt; core still owns the child armature
  and disposes it with the parent. Child armatures share the root event queue, so
  their lifecycle and frame events are forwarded as `DragonBonesEvent` messages
  with the child's `ArmatureIdx`.
- Visibility is hierarchical: visible slots are written as `Visibility::Inherited`,
  hidden ones as `Visibility::Hidden`, and the root's own `Visibility` is part of
  the dirty check — so `root.insert(Visibility::Hidden)` hides an armature like any
  other Bevy entity. The sync system is ordered before
  `VisibilitySystems::VisibilityPropagate`.
- Runtime `replace_texture_data` / `replace_skin` calls are picked up in the same
  frame: the dirty check hashes display-frame content (region, geometry identity,
  pivot, child armature), not just the display index.
- Runtime content commands: `ReplaceSkin`, `ReplaceSkinFrom` (another skeleton's
  skin + atlases), `ReplaceDisplay` / `ClearDisplay`, and `ReplaceAtlas` (one
  atlas page + image, with slot texture/UV refresh).
- Playback commands: `Seek` / `SeekProgress`, `SetLoop`, `SetLayer`, `SetGroup`,
  `FadeIn` / `FadeOut`; `PlayConfig` inherits the armature speed when
  `with_time_scale` is not set.
- Slot/armature commands: `SetSlotTint` (multiplier + offset), `SetSlotVisible`,
  `SetArmatureAlpha`, `SetFlip`.
- Multi-atlas skeletons: add `DragonBonesExtraAtlases([...])` next to
  `DragonBonesArmature`; each slot resolves its own atlas page image and material.
- Bone attachment: spawn `DragonBonesBoneAttachment { root, bone, offset }` on a
  root entity; it is positioned after the slot sync without spawning bone entities.
  `DragonBonesRuntime::bone_transform` provides the read-only query path.
- Color offset: non-zero offsets get a per-slot material uniform (shared materials
  stay zero-offset), so hit flashes / darkening do not break material batching.
- `DragonBonesSorting::armature_z_step` adds a depth offset once per top-level
  armature. Each slot adds `draw_rank * 0.001` and each child root inherits its
  parent slot's world transform. Changing the step updates idle armatures in
  the same frame and leaves the top-level entity's transform untouched.
- Color multipliers + global alpha baked into per-vertex colors, with one shared
  `DragonBonesMaterial` per `(atlas page, blend mode)` (see below).
- DragonBones blend modes: Normal / Add / Multiply / Screen through a custom
  `Material2d` (fixed-function blend states); Overlay and other modes that need
  render-target reads fall back to Normal.
- Slot draw order via Bevy's transparent-phase z sort.
- Visibility from slot/bone visibility and display presence.
- One-shot build requests: `DragonBonesArmature` is built when both assets are
  loaded; `DragonBonesArmatureState` reports `WaitingForAssets` / `Ready` /
  `Failed`, a failed build rolls its factory registrations back, and field
  changes after the build are ignored (warned once — switch animations with
  `DragonBonesCommand`).
- Despawn → dispose lifecycle: despawning the armature root releases the core
  armature (through the reference implementation's deferred `dispose` buffer),
  the skeleton/atlas registrations and the mesh/material assets.
- The adapter reads each slot by its stable `SlotIdx` and uses the current
  `draw_rank` for rendering. A display switch selects the new mesh's coordinate
  space before writing the slot's world transform.
- A pose hash and root affine comparison skip visual updates for idle armatures.
  See [Armature-level dirty check](#armature-level-dirty-check).
- Schedule-integration tests (`tests/schedule.rs`, with the real `TransformPlugin`)
  guard the direct `GlobalTransform` write against Bevy upgrades: the adapter must
  run after `TransformSystems::Propagate`, and later systems must see its values.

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
use dragonbones_bevy::DragonBonesRuntime;

app.world_mut()
    .get_non_send_mut::<DragonBonesRuntime>()
    .unwrap()
    .share_image_meshes = true;
```

The choice applies to new roots and their children. Identical atlas image,
local positions, UVs and linear vertex color allow slots to share one mesh.
Transforms, visibility, sorting and material offsets remain independent.
Compatible adjacent draws can batch. Separate depth ranges may still split
those batches. Empty displays and all mesh displays stay private.

A tint, global alpha or display write makes that slot private until teardown.
Switching the flag off only affects future builds. To disable sharing for
existing instances, turn it off and rebuild their roots. Keep it off if game
code edits `Assets<Mesh>` directly, since those writes affect every slot
that references the asset. If a slot handle is replaced or its asset is
removed, the adapter rebuilds a private mesh from the current display.

## Materials, per-slot color and blend modes

Slots need a per-slot tint, blend mode and (for multi-atlas rigs) atlas page.
The adapter creates **one shared `DragonBonesMaterial` per `(atlas page image,
blend mode)`** (`src/material.rs`) and bakes the DragonBones color multiplier +
global alpha into the mesh `ATTRIBUTE_COLOR` attribute. A non-zero color offset
uses a **dedicated per-slot material** (same `(image, blend)` otherwise) whose
`color_offset` uniform is updated in place, so offsets do not break sharing for
ordinary slots.

`DragonBonesMaterial` is a small custom `Material2d`:

- its material bindings are the atlas page texture, sampler and `color_offset`
  uniform;
- the blend mode is forwarded through `#[bind_group_data(DragonBonesBlend)]`, so
  Bevy compiles one pipeline per blend mode and every slot sharing
  `(image, blend)` shares one material asset and bind group;
- `specialize` replaces the color target's blend state:
  Normal `SrcAlpha/OneMinusSrcAlpha`, Add `SrcAlpha/One`, Multiply
  `Dst/OneMinusSrcAlpha`, Screen `One/OneMinusSrc` (all `BlendOperation::Add`,
  alpha component always `OVER`);
- the fragment shader (`src/dragonbones_material.wesl`) samples the atlas,
  multiplies by the vertex color, adds `color_offset`, then mirrors
  `ColorMaterial`'s output/tonemapping tail.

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
app.insert_resource(DragonBonesSyncConfig {
    skip_clean_armatures: false,
});
```

The sync benchmarks include idle and animated rigs, 16-level hierarchies
and a scene reduced from 1,024 parent-child pairs to one pair.

```text
cargo bench -p dragonbones-bevy
```

## Events

Core dispatches every animation event (`start`, `complete`, `loopComplete`,
`fadeIn*`, `frameEvent`, `soundEvent`, …) through the armature proxy. The adapter
installs `BevyArmatureProxy`, which records them in a queue; a system in
`DragonBonesSystems::Advance` drains the queue into `DragonBonesEvent` messages in
the same frame:

```rust
fn on_events(mut events: MessageReader<DragonBonesEvent>) {
    for event in events.read() {
        if event.event_type() == EventObject::COMPLETE {
            info!("animation finished for armature {:?}", event.armature);
        }
    }
}
```

`DragonBonesEvent` carries the core armature index and the complete core
`EventObject` (time, name, bone/slot names, action data, user data). Note that
core only *creates* an event when the proxy reports a listener for that type, so
`BevyArmatureProxy::has_db_event_listener` reports `true` for every type.

## Animation commands

Game code never touches the non-send runtime: it sends `DragonBonesCommand`
messages to the armature root entity. Commands are applied before the frame's
`advance_time`, so a `Play` starts animating in the same frame:

```rust
fn switch(mut commands: MessageWriter<DragonBonesCommand>, root: Entity) {
    commands.write(DragonBonesCommand::play(root, "walk"));
    commands.write(DragonBonesCommand::pause(root));
    commands.write(DragonBonesCommand::set_speed(root, 0.5));
    commands.write(DragonBonesCommand::play_config(
        root,
        DragonBonesPlayConfig::new("attack")
            .with_play_times(1)
            .with_fade_in_time(0.1)
            .with_position(0.2),
    ));
}
```

Supported actions: `Play` / `PlayConfig` (fade-in, start position, play count,
time scale) / `Stop` / `Pause` / `Resume` / `SetSpeed`. Core keeps the time scale
on each `AnimationState` (matching the reference runtime); the adapter layers an
armature-level `DragonBonesPlaybackState` on top so a `Play` inherits the speed
set by `SetSpeed` and an armature paused with `Pause` keeps clips started while
paused frozen. Failed commands (entity without an instance, disposed armature,
unknown animation in `play_config`) are reported through the
`DragonBonesCommandError` message. The demo's keyboard animation switching uses
this API.

## Not yet implemented

- A high-level animation state machine with transition priorities.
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

`crates/dragonbones-demo` scans `assets/` at startup and loads every rig it
finds (one subdirectory per rig). The command-line argument only picks the
initially selected rig; it does not change the load order:

```text
cargo run -p dragonbones-demo                     # first rig in load order
cargo run -p dragonbones-demo -- PlantAnimate     # start on the given rig
cargo run -p dragonbones-demo -- --list           # list rigs in load order
```

While the demo runs:

- click the buttons in the right-hand panel to switch rigs
- click an animation in the left-hand list to play it
- use the control bar to pause/resume, change speed (0.125x-8x), toggle loop,
  toggle bone gizmos, or spawn 8 extra instances for a quick stress check
- click anywhere on the timeline to seek to that time (stays paused when paused)
- keyboard: `Space` pause, `[`/`]` speed, `L` loop, `F1` gizmos, `M` stress,
  `Up`/`Down` rigs, `1`-`9` and `Left`/`Right` animations

The animation names and the rig list are read from each rig's skeleton JSON;
discovery order is the directory-name order (case-insensitive).
