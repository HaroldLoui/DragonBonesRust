//! 阶段 6：per-Armature 缓存帧（P1-4）。
//!
//! 官方把缓存放在共享 data 上；Rust data 不可变（D-3.3），因此每 Armature
//! 持有一份等价缓存（D-6.1）：
//! - `frames`：扁平 f64 数组，每槽位 10 个值（矩阵 a,b,c,d,tx,ty + rotation,skew,scaleX,scaleY）；
//! - `animations`：每个 AnimationData 的 `cachedFrames: bool[]` 与 bone/slot 索引表（初值 -1）。

use std::collections::HashMap;
use std::sync::Arc;

use super::{Bone, Slot};

use crate::geom::Matrix;
use crate::geom::transform::Transform;
use crate::model::ArmatureData;

#[derive(Debug, Default, Clone)]
pub struct AnimationFrameCache {
    pub cached_frames: Vec<bool>,
    pub bone_indices: HashMap<String, Vec<i32>>,
    pub slot_indices: HashMap<String, Vec<i32>>,
    pub rate: f64,
}

impl AnimationFrameCache {
    // The public per-target rows are fast, directly indexed views of the active
    // animation. Refresh them only on a rebind, reusing their existing capacity.
    pub(crate) fn bind(&self, host: &ArmatureData, bones: &mut [Bone], slots: &mut [Slot]) {
        fn bind_row(active: &mut Option<Vec<i32>>, source: Option<&Vec<i32>>) {
            if let Some(row) = source {
                active.get_or_insert_with(Vec::new).clone_from(row);
            } else {
                *active = None;
            }
        }

        for bone in bones {
            bind_row(
                &mut bone.cached_frame_indices,
                self.bone_indices.get(&bone.bone_name),
            );
        }
        let default_skin = host
            .default_skin
            .as_deref()
            .and_then(|name| host.get_skin(name));
        for slot in slots {
            // Animation.ts:211-225 checks identity, including when another
            // data set exports a skin and display with exactly the same names.
            let first = slot
                .display_frames
                .first()
                .and_then(|frame| frame.raw_display_data.as_ref());
            let from_default = first.zip(default_skin).is_some_and(|(raw, skin)| {
                skin.get_displays(&slot.slot_name).is_some_and(|displays| {
                    displays
                        .iter()
                        .flatten()
                        .any(|display| Arc::ptr_eq(raw, display))
                })
            });
            let row = if from_default {
                self.slot_indices.get(&slot.slot_name)
            } else {
                None
            };
            bind_row(&mut slot.cached_frame_indices, row);
        }
    }

    // Only a miss can change an offset. A slot can miss even on a bone-cache
    // hit (e.g. the default skin was restored after the frame was cached).
    pub(super) fn pending_slot(&mut self, index: usize, slot: &Slot) -> Option<&mut i32> {
        if *slot.cached_frame_indices.as_ref()?.get(index)? >= 0 {
            return None;
        }
        self.slot_indices.get_mut(&slot.slot_name)?.get_mut(index)
    }

    // Publish the hit bit only after all offsets have been written back.
    pub(super) fn finish_frame(&mut self, index: usize, bones: &[Bone]) {
        let Some(false) = self.cached_frames.get(index) else {
            return;
        };
        for bone in bones {
            if let Some(offset) = bone
                .cached_frame_indices
                .as_ref()
                .and_then(|row| row.get(index))
                && let Some(row) = self.bone_indices.get_mut(&bone.bone_name)
            {
                row[index] = *offset;
            }
        }
        self.cached_frames[index] = true;
    }
}

#[derive(Debug, Default, Clone)]
pub struct FrameCache {
    pub frames: Vec<f64>,
    pub animations: HashMap<String, AnimationFrameCache>,
}

impl FrameCache {
    /// 对齐 `ArmatureData.cacheFrames` / `AnimationData.cacheFrames`。
    ///
    /// 官方 `if (cacheFrameRate > 0) return`（TODO clear）；这里同样只初始化一次。
    pub fn initialize(&mut self, armature_data: &ArmatureData, rate: f64) {
        if rate <= 0.0 || !self.animations.is_empty() {
            return;
        }
        for (name, animation) in &armature_data.animations {
            let cache_rate = (rate * animation.scale).ceil().max(1.0);
            let count = (cache_rate * animation.duration).ceil() as usize + 1;
            let mut cache = AnimationFrameCache {
                cached_frames: vec![false; count],
                bone_indices: HashMap::with_capacity(armature_data.sorted_bones.len()),
                slot_indices: HashMap::with_capacity(armature_data.sorted_slots.len()),
                rate: cache_rate,
            };
            for bone in &armature_data.sorted_bones {
                cache.bone_indices.insert(bone.clone(), vec![-1; count]);
            }
            for slot in &armature_data.sorted_slots {
                cache.slot_indices.insert(slot.clone(), vec![-1; count]);
            }
            self.animations.insert(name.clone(), cache);
        }
    }

    #[must_use]
    pub fn animation(&self, name: &str) -> Option<&AnimationFrameCache> {
        self.animations.get(name)
    }

    pub fn animation_mut(&mut self, name: &str) -> Option<&mut AnimationFrameCache> {
        self.animations.get_mut(name)
    }

    /// 对齐 `ArmatureData.setCacheFrame`。
    pub fn set_frame(&mut self, matrix: &Matrix, transform: &Transform) -> i32 {
        let offset = self.frames.len() as i32;
        self.frames.extend_from_slice(&[
            matrix.a,
            matrix.b,
            matrix.c,
            matrix.d,
            matrix.tx,
            matrix.ty,
            transform.rotation,
            transform.skew,
            transform.scale_x,
            transform.scale_y,
        ]);
        offset
    }

    /// 对齐 `ArmatureData.getCacheFrame`。
    pub fn get_frame(&self, matrix: &mut Matrix, transform: &mut Transform, offset: i32) {
        let offset = offset as usize;
        let Some(values) = self.frames.get(offset..offset + 10) else {
            return;
        };
        matrix.a = values[0];
        matrix.b = values[1];
        matrix.c = values[2];
        matrix.d = values[3];
        matrix.tx = values[4];
        matrix.ty = values[5];
        transform.rotation = values[6];
        transform.skew = values[7];
        transform.scale_x = values[8];
        transform.scale_y = values[9];
        transform.x = matrix.tx;
        transform.y = matrix.ty;
    }
}
