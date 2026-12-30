//! Pure-Rust DragonBones 2D skeletal animation runtime core (`f64` math,
//! engine-agnostic with no renderer dependencies).
//!
//! Architecture mirrors `DragonBonesJS/DragonBones/src/dragonBones/`:
//! - [`geom`]: 2D math types (`Matrix`, `Transform`, `Point`, `Rectangle`, `ColorTransform`)
//! - [`core`]: Runtime constants and DragonBones enums
//! - [`model`]: Parsed skeleton, armature, skin, animation, constraint, and atlas models
//! - [`parser`]: JSON (`ObjectDataParser`) and binary (`BinaryDataParser`) parsers
//! - [`armature`]: Runtime `Armature`, `Bone`, `Slot`, `Surface`, constraints, and pose cache
//! - [`animation`]: `Animation`, `AnimationState`, `WorldClock`, blending, masks, and timelines
//! - [`event`]: `EventObject` and event dispatcher traits
//! - [`factory`]: `BaseFactory` for asset registration, armature assembly, and runtime replacement

pub mod animation;
pub mod armature;
pub mod core;
pub mod event;
pub mod factory;
pub mod geom;
pub mod model;
pub mod parser;
