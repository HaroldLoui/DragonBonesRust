# dragonbones-core

Pure-Rust reimplementation of the [DragonBones](https://github.com/DragonBones/DragonBonesJS) 2D skeletal animation runtime core, engine-agnostic with no Bevy or GPU dependencies.

## Features

- **Data formats**: Parses DragonBones JSON (`*_ske.json`, `*_tex.json`) and binary (`*.dbbin`) skeletons and multi-page texture atlases.
- **Full runtime evaluation in `f64`**: Bones, slots, skins, draw-order timelines, color transforms, IK / path constraints, weighted mesh skinning, FFD (deform) timelines, Surface meshes, nested child armatures, and frame/sound events.
- **Animation mixing & caching**: Multi-layer playback, fade-in/fade-out, bone masks, and optional pose-frame caching (`cache_frame_rate`) matching the reference TypeScript runtime.
- **Engine-agnostic integration**: Implement [`armature::IArmatureProxy`] / [`event::IEventDispatcher`] or use [`dragonbones-bevy`](https://crates.io/crates/dragonbones-bevy) for Bevy 0.20 2D rendering.

## Quick start

```rust,no_run
use dragonbones_core::armature::NullArmatureProxy;
use dragonbones_core::factory::BaseFactory;
use serde_json::Value;

let skeleton: Value = serde_json::from_str(&std::fs::read_to_string("Dragon_ske.json")?)?;
let atlas: Value = serde_json::from_str(&std::fs::read_to_string("Dragon_tex.json")?)?;

let mut factory = BaseFactory::new();
factory.parse_dragon_bones_data(&skeleton, "dragon")?;
factory.parse_texture_atlas_data(&atlas, "dragon");

let armature = factory
    .build_armature(
        "Dragon",
        "dragon",
        "",
        "dragon",
        Box::new(NullArmatureProxy::new()),
    )
    .expect("build armature");
factory.attach_armature(factory.root_clock(), armature)?;
factory
    .armature_mut(armature)
    .animation
    .play(Some("stand"), 0);

factory.advance_time(1.0 / 60.0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Module overview

- `geom`: 2D math types (`Matrix`, `Transform`, `Point`, `Rectangle`, `ColorTransform`).
- `core`: Runtime constants and DragonBones enums.
- `model`: Parsed skeleton, armature, skin, animation, constraint, and atlas data models.
- `parser`: JSON (`ObjectDataParser`) and binary (`BinaryDataParser`) parsers.
- `armature`: Runtime `Armature`, `Bone`, `Slot`, `Surface`, constraints, and pose cache.
- `animation`: `Animation`, `AnimationState`, `WorldClock`, blend states, bone masks, and timelines.
- `event`: `EventObject` and event dispatcher traits.
- `factory`: `BaseFactory` for data registration, armature assembly, and skin/texture replacement.

## License

Dual-licensed under [MIT](https://github.com/HaroldLoui/DragonBonesRust/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/HaroldLoui/DragonBonesRust/blob/main/LICENSE-APACHE).
