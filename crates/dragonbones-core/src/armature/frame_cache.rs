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

/// A hit skips the bone axes, leaving their *local* poses stale. A later
/// partial animation may move the parent while retaining that local pose.
/// Keep only non-identity components alongside the ten-value global records.
#[derive(Default)]
pub(super) struct LocalPoseCache {
    records: Vec<LocalPose>,
    components: Vec<f64>,
    pub(super) variants: PoseVariants,
}

#[derive(Default, Clone, Copy)]
struct LocalPose {
    start: u32,
    present: u8,
}

impl LocalPoseCache {
    // Record offsets in FrameCache::frames count f64s, not records.
    const WIDTH: usize = 10;
    const IDENTITY: [f64; 6] = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0];

    fn save(&mut self, offset: i32, pose: Transform) {
        let Ok(offset) = usize::try_from(offset) else {
            return;
        };
        let index = offset / Self::WIDTH;
        // Offsets are appended in bone order. Several frames can refer to
        // the same record. Leave holes for slots and identity poses.
        if index < self.records.len() || pose == Transform::default() {
            return;
        }
        // At most six values per ten-value record addressed by an i32.
        let start = self.components.len() as u32;
        let mut present = 0;
        let values = [
            pose.x,
            pose.y,
            pose.skew,
            pose.rotation,
            pose.scale_x,
            pose.scale_y,
        ];
        for (i, value) in values.into_iter().enumerate() {
            if value != Self::IDENTITY[i] {
                present |= 1 << i;
                self.components.push(value);
            }
        }
        self.records.resize(index + 1, LocalPose::default());
        self.records[index] = LocalPose { start, present };
    }

    fn pose(&self, offset: usize) -> Transform {
        let Some(record) = self.records.get(offset / Self::WIDTH) else {
            return Transform::default();
        };
        let mut pose = Self::IDENTITY;
        let mut next = record.start as usize;
        for (i, field) in pose.iter_mut().enumerate() {
            if record.present & (1 << i) != 0 {
                *field = self.components[next];
                next += 1;
            }
        }
        let [x, y, skew, rotation, scale_x, scale_y] = pose;
        Transform::new(x, y, skew, rotation, scale_x, scale_y)
    }

    pub(super) fn restore(&self, bones: &mut [Bone], frame: usize) {
        for bone in bones {
            if let Some(offset) = bone
                .cached_frame_indices
                .as_ref()
                .and_then(|row| row.get(frame))
                .and_then(|&offset| usize::try_from(offset).ok())
            {
                bone.animation_pose = self.pose(offset);
            }
        }
    }
}

/// The last pass can hold the final key instead of wrapping. Flips affect
/// global matrices as well. Each clip allocates extra index tables only for
/// variants actually sampled. The global and local pose storage is shared.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct PoseKey {
    terminal: bool,
    flip_x: bool,
    flip_y: bool,
}

#[derive(Default)]
pub(crate) struct PoseVariants(HashMap<String, ClipVariants>);

#[derive(Default)]
struct ClipVariants {
    active: PoseKey,
    // At most seven inactive combinations of the three flags.
    saved: Vec<(PoseKey, AnimationFrameCache)>,
}

pub(crate) struct ActiveCache<'a> {
    pub rows: &'a mut AnimationFrameCache,
    variants: &'a mut PoseVariants,
    key: PoseKey,
    pub switched: bool,
}

impl<'a> ActiveCache<'a> {
    pub fn new(
        rows: &'a mut AnimationFrameCache,
        variants: &'a mut PoseVariants,
        flip_x: bool,
        flip_y: bool,
    ) -> Self {
        Self {
            rows,
            variants,
            key: PoseKey {
                terminal: false,
                flip_x,
                flip_y,
            },
            switched: false,
        }
    }

    /// Select after the action axis advanced, so a seek or a large step
    /// crossing a loop boundary takes effect on this very sample.
    pub fn select_pass(&mut self, clip: &str, terminal: bool) {
        self.key.terminal = terminal;
        let is_default = self.key == PoseKey::default();
        let variants = &mut self.variants.0;
        if is_default && variants.is_empty() {
            return;
        }
        let clip = match variants.get_mut(clip) {
            Some(clip) => clip,
            None if !is_default => variants.entry(clip.to_owned()).or_default(),
            None => return,
        };
        if clip.active == self.key {
            return;
        }
        self.switched = true;
        let previous = std::mem::replace(&mut clip.active, self.key);
        if let Some((key, rows)) = clip.saved.iter_mut().find(|(key, _)| *key == self.key) {
            *key = previous;
            std::mem::swap(self.rows, rows);
        } else if self.rows.cached_frames.iter().any(|&set| set) {
            let fresh = self.rows.empty_like();
            clip.saved
                .push((previous, std::mem::replace(self.rows, fresh)));
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct AnimationFrameCache {
    pub cached_frames: Vec<bool>,
    pub bone_indices: HashMap<String, Vec<i32>>,
    pub slot_indices: HashMap<String, Vec<i32>>,
    pub rate: f64,
}

impl AnimationFrameCache {
    fn empty_like(&self) -> Self {
        let empty = |rows: &HashMap<String, Vec<i32>>| {
            rows.iter()
                .map(|(name, row)| (name.clone(), vec![-1; row.len()]))
                .collect()
        };
        Self {
            cached_frames: vec![false; self.cached_frames.len()],
            bone_indices: empty(&self.bone_indices),
            slot_indices: empty(&self.slot_indices),
            rate: self.rate,
        }
    }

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
    pub(super) fn finish_frame(
        &mut self,
        index: usize,
        bones: &[Bone],
        local: &mut LocalPoseCache,
    ) {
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
                local.save(*offset, bone.animation_pose);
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

#[cfg(test)]
mod tests {
    use super::{LocalPoseCache, Transform};

    #[test]
    fn sparse_poses_round_trip_each_subset_of_transform_components() {
        fn pose(bits: usize) -> Transform {
            let mut fields = LocalPoseCache::IDENTITY;
            for (i, field) in fields.iter_mut().enumerate() {
                if bits & (1 << i) != 0 {
                    *field = [2.0, -3.0, 0.125, -0.25, 0.0, -1.0][i];
                }
            }
            let [x, y, skew, rotation, sx, sy] = fields;
            Transform::new(x, y, skew, rotation, sx, sy)
        }

        let mut cache = LocalPoseCache::default();
        for bits in 0..64 {
            // Interleave slot records, which have no local bone pose.
            cache.save((bits * 20) as i32, pose(bits));
        }
        for bits in 0..64 {
            assert_eq!(cache.pose(bits * 20), pose(bits));
            assert_eq!(cache.pose(bits * 20 + 10), Transform::default());
        }
    }
}
