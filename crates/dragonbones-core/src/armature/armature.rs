//! `armature/Armature.ts`（941 行）——骨架运行时容器。
//!
//! 阶段 3：字段 + 查询/注册类小方法，以及任务 6 的逻辑体——`advance_time` 主循环、
//! `invalid_update`、`on_clear`、`contains_point` / `intersects_segment`
//! （均对齐 `armature/Armature.ts` 逐行翻译）。
//!
//! 借用策略（指南任务 6 坑 4）：骨架被 `take` 出 arena 后经 [`crate::armature::RuntimeCtx`]
//! 访问**其他**骨架；`advance_time` 内部用字段级解构（`let Self { … } = self`）把
//! bones/slots/constraints/actions/animation/proxy 拆成互不冲突的切片借用。

use super::bone::Bone;
use super::constraint::Constraint;
use super::frame_cache::{ActiveCache, FrameCache, LocalPoseCache};
use super::i_armature_proxy::ArmatureProxy;
use super::slot::{Slot, SlotUpdateCtx};
use super::{ArmatureIdx, BoneIdx, ConstraintIdx, DisplayHandle, RuntimeCtx, SlotIdx};
use crate::animation::world_clock::ClockId;
use crate::animation::{Animation, AnimationUpdateCtx};
use crate::core::enums::ActionType;
use crate::event::EventObject;
use crate::geom::Point;
use crate::model::{ArmatureData, DragonBonesData};
use serde_json::Value;
use std::cmp::Ordering;
use std::sync::Arc;

/// Dense creation-order storage and a permutation for ordered traversal.
/// Insert through `push` or `Armature::add_slot` so both stay in sync.
#[derive(Default)]
pub struct SlotStorage {
    entries: Vec<Slot>,
    draw_order: Vec<SlotIdx>,
}

impl SlotStorage {
    pub fn first_mut(&mut self) -> Option<&mut Slot> {
        self.entries.first_mut()
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut Slot> {
        self.entries.get_mut(index)
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Slot> {
        self.entries.iter_mut()
    }

    pub fn push(&mut self, mut slot: Slot) {
        slot.idx = SlotIdx(self.entries.len() as u32);
        slot.draw_rank = self.entries.len();
        self.draw_order.push(slot.idx);
        self.entries.push(slot);
    }

    pub fn clear(&mut self) {
        self.draw_order.clear();
        self.entries.clear();
    }
}

impl std::ops::Deref for SlotStorage {
    type Target = [Slot];
    fn deref(&self) -> &[Slot] {
        &self.entries
    }
}

impl std::ops::Index<usize> for SlotStorage {
    type Output = Slot;
    fn index(&self, index: usize) -> &Slot {
        &self.entries[index]
    }
}

impl std::ops::IndexMut<usize> for SlotStorage {
    fn index_mut(&mut self, index: usize) -> &mut Slot {
        &mut self.entries[index]
    }
}

impl<'a> IntoIterator for &'a SlotStorage {
    type Item = &'a Slot;
    type IntoIter = std::slice::Iter<'a, Slot>;
    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

/// 对齐 `Armature`（Armature.ts:42）。
///
/// 字段默认值逐行对齐 `_onClear`（Armature.ts:122-181，见各字段注释）。
/// TS 的 `_armatureData: ArmatureData` 在 Rust 拆成 `data: Arc<DragonBonesData>` +
/// `armature_name`（D-3.3 名字解析，`armature_data()` 即 `data.armatures[name]`）。
pub struct Armature {
    /// 本骨架在 factory arena 中的索引（D-3.1；`proxy.db_init(idx)` 用）。
    pub idx: ArmatureIdx,
    /// 骨架名（→ `data.armatures[name]`，D-3.3）。
    pub armature_name: String,
    /// 构建时使用的图集缓冲 key（`BuildArmaturePackage.texture_atlas_name`）。
    ///
    /// 运行时 `replace_*` 需要按图集解析新显示的 `TextureData`；TS 在
    /// `_getSlotDisplay` 里从 `displayData.parent...name` 反推 data name，Rust 的
    /// data 层不可变、也没有对象 parent 链，因此在 build 时把实际 key 记在
    /// Armature 上。空串表示 build 时未指定（`_getTextureData` 走 autoSearch）。
    pub texture_atlas_name: String,
    /// 阶段 2 产物根（D-3.3：运行时不借生命周期，`Arc` 持有；data 解析后不可变）。
    pub data: Arc<DragonBonesData>,
    /// 对齐 `inheritAnimation`（Armature.ts:63），`_onClear` = **true**（Armature.ts:155）。
    pub inherit_animation: bool,
    /// 对齐 `userData`（Armature.ts:67），`_onClear` = null（Armature.ts:156）。
    pub user_data: Option<Value>,
    /// 对齐 `_lockUpdate`（Armature.ts:71），`_onClear` = false（:158）。
    pub lock_update: bool,
    /// 对齐 `_slotsDirty`（Armature.ts:72），`_onClear` = **true**（:159）。
    pub slots_dirty: bool,
    /// 对齐 `_zOrderDirty`（Armature.ts:73），`_onClear` = false（:160）。
    pub z_order_dirty: bool,
    /// 对齐 `_zIndexDirty`（Armature.ts:77），`_onClear` = false（:161）。
    pub z_index_dirty: bool,
    /// 对齐 `_alphaDirty`（Armature.ts:81），`_onClear` = **true**（:162）。
    pub alpha_dirty: bool,
    /// 对齐 `_flipX`（Armature.ts:82），`_onClear` = false（:163）；只由 setter 写（:705-715）。
    pub flip_x: bool,
    /// 对齐 `_flipY`（Armature.ts:83），`_onClear` = false（:164）。
    pub flip_y: bool,
    /// 对齐 `_cacheFrameIndex`（Armature.ts:87），`_onClear` = -1（:165）。
    pub cache_frame_index: i32,
    /// 阶段 6：运行时 cacheFrameRate（D-6.2）。
    pub runtime_cache_frame_rate: f64,
    /// 阶段 6：per-Armature 缓存帧（D-6.1）。
    pub frame_cache: FrameCache,
    local_poses: Option<Box<LocalPoseCache>>,
    /// 对齐 `_alpha`（Armature.ts:88），`_onClear` = 1.0（:166）。
    pub alpha: f64,
    /// 对齐 `_globalAlpha`（Armature.ts:92），`_onClear` = 1.0（:167）。
    pub global_alpha: f64,
    /// 对齐 `_bones`（Armature.ts:93）——创建序 = `sortedBones` 拓扑序（F3.2）。
    pub bones: Vec<Bone>,
    /// Slots in permanent creation order. Use `get_slots()` for draw order
    /// and `add_slot()` to register a new slot.
    pub slots: SlotStorage,
    /// 对齐 `_constraints`（Armature.ts:98）——阶段 3 收口（F3.1 已证伪「无约束」）：
    /// 龙/Rooster×3 共 4 个 IK 经 `_build_constraints` 登记；Path 素材 0 个。
    pub constraints: Vec<Constraint>,
    /// 对齐 `_actions`（Armature.ts:99）——action 队列（阶段 3 结构保留、恒空）。
    pub actions: Vec<EventObject>,
    /// 对齐 `_animation`（Armature.ts:104，init 时创建）。
    pub animation: Animation,
    /// 对齐 `_proxy`（Armature.ts:105，init 时写入）。
    pub proxy: Box<dyn ArmatureProxy>,
    /// 对齐 `_display`（Armature.ts:106）——子骨架槽显示切换时读
    /// `childArmature.display`（Slot.ts:512）。
    pub display: DisplayHandle,
    /// 对齐 `_parent`（Armature.ts:120，子骨架回指父插槽）——D-3.2 索引解环。
    pub parent: Option<(ArmatureIdx, SlotIdx)>,
    /// Clock 回指（Armature.ts:116）；只允许经 runtime 关系操作更新。
    pub(super) clock: Option<ClockId>,
    // D-5.1：官方 `_dragonBones`（Armature.ts:115）由 `BaseFactory` 的
    // `event_manager` + `pending_recycles` 承担；Armature 不存第二份 runtime owner。
    // TODO 阶段 6（P1-5）: `_replaceTextureAtlasData`（:110）、`_replacedTexture`（:111）
}

impl Armature {
    /// 构造 + `init`（TS `Armature.init(armatureData, proxy, display, dragonBones)`，
    /// Armature.ts:274-291：写 data/proxy/display、`proxy.dbInit(this)`、
    /// `animation.init(this)`）。
    ///
    /// Rust 无池：构造即初始化（`_armatureData !== null` 幂等 guard 不再需要，
    /// 记 `model_mapping.md` §4 池语义偏差）。
    #[must_use]
    pub fn new(
        idx: ArmatureIdx,
        data: Arc<DragonBonesData>,
        armature_name: impl Into<String>,
        proxy: Box<dyn ArmatureProxy>,
        display: DisplayHandle,
    ) -> Self {
        let armature_name = armature_name.into();
        let model = data.armatures.get(&armature_name);
        let bone_count = model.map_or(0, |data| data.sorted_bones.len());
        let slot_count = model.map_or(0, |data| data.sorted_slots.len());
        let mut armature = Self {
            idx,
            data,
            armature_name,
            texture_atlas_name: String::new(),
            inherit_animation: true, // _onClear Armature.ts:155
            user_data: None,         // :156
            lock_update: false,      // :158
            slots_dirty: true,       // :159
            z_order_dirty: false,    // :160
            z_index_dirty: false,    // :161
            alpha_dirty: true,       // :162
            flip_x: false,           // :163
            flip_y: false,           // :164
            cache_frame_index: -1,   // :165
            runtime_cache_frame_rate: 0.0,
            frame_cache: FrameCache::default(),
            local_poses: None,
            alpha: 1.0,                            // :166
            global_alpha: 1.0,                     // :167
            bones: Vec::with_capacity(bone_count), // :168
            slots: SlotStorage {
                entries: Vec::with_capacity(slot_count),
                draw_order: Vec::with_capacity(slot_count),
            }, // :169
            constraints: Vec::new(),               // :170
            actions: Vec::new(),                   // :171
            animation: Animation::new(),           // :173
            proxy,                                 // :174
            display,                               // :175
            parent: None,                          // :180
            clock: None,                           // :116
        };
        armature.proxy.db_init(idx); // Armature.ts:288
        armature.animation.init(
            idx,
            Arc::clone(&armature.data),
            armature.armature_name.clone(),
        ); // Armature.ts:289-290（动画数据表只读绑定）
        armature
    }

    /// 对齐 `Armature.armatureData` getter（Armature.ts:806-808）。
    ///
    /// # Panics
    /// `build` 后 `armature_name` 必存在于 `data.armatures`；不存在说明装配时
    /// 数据被换（对应 TS `_armatureData === null` 的已 dispose 警告分支，
    /// Rust 持 `Arc` 不可达，见 `model_mapping.md` §4 偏差）。
    #[must_use]
    pub fn armature_data(&self) -> &ArmatureData {
        self.data
            .armatures
            .get(&self.armature_name)
            .expect("armature data not found (dangling armature_name)")
    }

    /// 对齐 `Armature.name` getter（Armature.ts:791-793）。
    #[must_use]
    pub fn name(&self) -> &str {
        &self.armature_name
    }

    /// Clock currently advancing this Armature, if attached.
    #[must_use]
    pub fn clock(&self) -> Option<ClockId> {
        self.clock
    }

    /// 返回配置的缓存帧率。当前播放是否使用缓存取决于姿势能否复用。
    ///
    /// 单个宿主动画淡入完成、权重为 1、无遮罩、非叠加、重置默认姿势且允许
    /// 控制显示时才使用完整姿势缓存。其他状态按实际时间求值，帧号为 `-1`。
    /// 与 DragonBonesJS 的兼容性差异见 `docs/model_mapping.md` D-6.20。
    #[must_use]
    pub fn cache_frame_rate(&self) -> f64 {
        self.runtime_cache_frame_rate
    }

    /// 对齐 `Armature.cacheFrameRate` setter（Armature.ts:768-779）+
    /// `ArmatureData.cacheFrames`（ArmatureData.ts:269-278）的本地语义。
    ///
    /// TS 两层语义（逐行）：
    /// ```text
    /// set cacheFrameRate(value) {                       // Armature.ts:768
    ///     if (data.cacheFrameRate !== value) {          // :769 外层：不等才进入
    ///         data.cacheFrames(value);                  // :771
    ///         for (slot of slots) slot.childArmature?.cacheFrameRate = value;  // :773-777
    ///     }
    /// }
    /// cacheFrames(rate) {                               // ArmatureData.ts:269
    ///     if (this.cacheFrameRate > 0) return;          // :270-272 已缓存：**不赋值**
    ///     this.cacheFrameRate = rate;                   // :274
    ///     for (k in animations) animations[k].cacheFrames(this.cacheFrameRate);
    /// }
    /// ```
    /// 关键修正（D-6.2）：Rust 原实现先写 `runtime_cache_frame_rate` 再
    /// `initialize`（后者在“已初始化”时早退）→ 第二次设置后 getter 报新值而
    /// 帧表仍是旧值。现在只在 `cacheFrames` 真正赋值成功时才写字段：
    /// `runtime_cache_frame_rate > 0` 时整段早退（getter/表保持旧值一致）。
    ///
    /// 返回值 = TS:769 外层分支是否进入（`data.cacheFrameRate !== value`）。
    /// 调用方（[`crate::factory::BaseFactory::set_armature_cache_frame_rate`]、
    /// Slot 子骨架继承）据此决定是否继续递归 child armature（Armature.ts:773-777）。
    /// 本方法本身**不递归**：child 关系在 arena（`ArmatureIdx`）里，递归由调用方完成。
    ///
    /// `value.max(0.0)`：Rust 既有 clamp（TS 允许负值且 `AnimationData.cacheFrames`
    /// 会 `max(..., 1)`；负 rate 在 Rust 侧无消费语义，保留 clamp 以免引入
    /// `runtime_cache_frame_rate < 0` 的新状态，见 D-6.2）。
    pub fn set_cache_frame_rate(&mut self, value: f64) -> bool {
        let value = value.max(0.0);
        if self.runtime_cache_frame_rate == value {
            return false; // :769 外层相等 → 不赋值、不递归
        }
        if self.runtime_cache_frame_rate > 0.0 {
            return true; // :270-272 `cacheFrameRate > 0` 早退（不赋值）→ 外层已进入
        }
        self.runtime_cache_frame_rate = value; // :274
        if value > 0.0 {
            let armature_data = self
                .data
                .armatures
                .get(&self.armature_name)
                .expect("armature data");
            self.frame_cache.initialize(armature_data, value);
            self.animation.mark_animation_dirty();
        }
        true
    }

    /// 对齐 `Armature.getBone(name)`（Armature.ts:589，线性遍历按名找）。
    #[must_use]
    pub fn get_bone(&self, bone_name: &str) -> Option<BoneIdx> {
        self.bones
            .iter()
            .position(|b| b.bone_name == bone_name)
            .map(|i| BoneIdx(i as u32))
    }

    /// 对齐 `Armature.getSlot(name)`（Armature.ts:631-639，线性按名找）。
    ///
    /// 返回**创建序身份** `slot.idx`（TS 返回 Slot 对象本身）——不可返回数组位置：
    /// 此索引在 z-order 变化后仍可直接访问 slots。
    #[must_use]
    pub fn get_slot(&self, slot_name: &str) -> Option<SlotIdx> {
        self.slots
            .iter()
            .find(|s| s.slot_name == slot_name)
            .map(|s| s.idx)
    }

    /// 对齐 `Armature.getBones()`（Armature.ts:677-679）。
    #[must_use]
    pub fn get_bones(&self) -> &[Bone] {
        &self.bones
    }

    /// 对齐 `Armature.getSlots()`（Armature.ts:692）。
    pub fn get_slots(&self) -> impl DoubleEndedIterator<Item = &Slot> + ExactSizeIterator {
        self.slots
            .draw_order
            .iter()
            .map(|id| &self.slots[id.index()])
    }

    /// 对齐 `Armature._bufferAction(action, append)`（Armature.ts:235-242）。
    ///
    /// 偏差：TS 按对象身份 `indexOf` 去重；Rust 事件为值语义、每次都是新值，
    /// 直接入队（与 D-4.1 同源）。`append=false` 头插（子骨架动作用，Slot.ts:571）。
    pub fn buffer_action(&mut self, action: EventObject, append: bool) {
        if append {
            self.actions.push(action);
        } else {
            self.actions.insert(0, action);
        }
    }

    /// 对齐 `flipX` setter（Armature.ts:708-715：变化时 `invalidUpdate()`）。
    pub fn set_flip_x(&mut self, value: bool) {
        if self.flip_x != value {
            self.flip_x = value;
            self.invalid_update(None, false);
        }
    }

    /// 对齐 `flipY` setter（Armature.ts:729-736）。
    pub fn set_flip_y(&mut self, value: bool) {
        if self.flip_y != value {
            self.flip_y = value;
            self.invalid_update(None, false);
        }
    }

    /// 对齐 `alpha` setter（Armature.ts:705-715）：修改后标记 alpha 脏，
    /// 由下一次 `Armature::advance_time` 传播到 slot。
    pub fn set_alpha(&mut self, value: f64) {
        if self.alpha != value {
            self.alpha = value;
            self.alpha_dirty = true;
        }
    }

    // 对齐 `Armature._sortZOrder(slotIndices, offset)`（Armature.ts:185-207）。
    //（Armature.ts:185-207）——按 `armatureData.sortedSlots` 序重发 zOrder：
    // `isOriginal = slotIndices === null`；`_zOrderDirty || !isOriginal` 时循环取
    // `slotIndex = isOriginal ? i : slotIndices[offset + i]`，下标越界（`<0 || >= l`）
    // **continue 跳过**，命中的槽 `slot._setZOrder(i)`；循环后置 `_slotsDirty = true`、
    // `_zOrderDirty = !isOriginal`。消费方 = ZOrder 时间轴 `TimelineState.ts:80/278/281`
    // 越界跳过会让个别槽保留旧 zOrder → timeline golden 接入时复核
    // D-4.29 等键可达性（见 `advance_time` ③ 排序处注释）。

    /// 对齐 `Armature._addBone(value)`（Armature.ts:211-215）。
    ///
    /// TS 按对象身份 `indexOf` 去重；Rust 骨骼按创建序推入（`Bone::init` 已预置
    /// `idx = bones.len()`），重名说明数据异常 → `log::warn!` 后忽略本次推入。
    pub fn add_bone(&mut self, bone: Bone) {
        if self.bones.iter().any(|b| b.bone_name == bone.bone_name) {
            log::warn!(
                "duplicate bone `{}` in armature `{}`",
                bone.bone_name,
                self.armature_name
            );
            return;
        }
        self.bones.push(bone);
    }

    /// 对齐 `Armature._addSlot(value)`（Armature.ts:219-223），同上（`Slot::init` 预置 idx）。
    pub fn add_slot(&mut self, slot: Slot) {
        if self.slots.iter().any(|s| s.slot_name == slot.slot_name) {
            log::warn!(
                "duplicate slot `{}` in armature `{}`",
                slot.slot_name,
                self.armature_name
            );
            return;
        }
        self.slots.push(slot);
    }

    /// 对齐 `Armature._addConstraint(value)`（Armature.ts:227-231）。
    pub fn add_constraint(&mut self, mut constraint: Constraint) {
        if self.constraints.iter().any(|c| c.name == constraint.name) {
            log::warn!(
                "duplicate constraint `{}` in armature `{}`",
                constraint.name,
                self.armature_name
            );
            return;
        }
        constraint.idx = ConstraintIdx(self.constraints.len() as u32);
        self.constraints.push(constraint);
    }

    /// Sorts slots into the animation's z-order and marks the slot list dirty.
    /// `slot_indices == None` restores model order; otherwise indices are read
    /// from the Step frame slice starting at `offset`.
    pub fn sort_z_order(&mut self, slot_indices: Option<&[i32]>, offset: usize) {
        let is_original = slot_indices.is_none();
        if !self.z_order_dirty && is_original {
            return;
        }
        crate::armature::slot::apply_z_order(
            &mut self.slots.entries,
            &self.data.armatures[&self.armature_name].sorted_slots,
            slot_indices,
            offset,
        );
        self.slots_dirty = true;
        self.z_order_dirty = !is_original;
    }

    fn process_child_animation_requests(
        animation: &mut Animation,
        slots: &[Slot],
        draw_order: &[SlotIdx],
        world: &mut RuntimeCtx<'_>,
    ) {
        for animation_name in animation.drain_child_requests() {
            for id in draw_order {
                let slot = &slots[id.index()];
                let Some(child_idx) = slot.child_armature else {
                    continue;
                };
                let should_inherit = world.armature(child_idx).is_some_and(|child| {
                    child.inherit_animation
                        && child.animation.has_animation(&animation_name)
                        && child.animation.get_state(&animation_name, -1).is_none()
                });
                if should_inherit && let Some(child) = world.armature_mut(child_idx) {
                    child.animation.fade_in(&animation_name);
                }
            }
        }
    }

    /// 对齐 `Armature.advanceTime(passedTime)`（`armature/Armature.ts:295-387`）——
    /// 骨架主循环。顺序契约（TS 逐行，笔记 B2「更新顺序契约」）：
    /// 锁 → animation（:313）→ 槽排序（:315-326）→ alpha 传播（:328-339）→
    /// bones（:343-345）→ slots（:347-349）→ actions（:352-383）→ 解锁 + `dbUpdate`（:385-386）。
    ///
    /// 与 TS 的已记偏差：
    /// - `:302/:306` 两个 warn-return 不可达——Rust 持 `Arc<DragonBonesData>`，
    ///   `_armatureData === null` / 数据被 factory.clear 的分支不存在
    ///   （`model_mapping.md` §4 数据销毁语义偏差）→ 不复刻，直接继续。
    /// - `:313` AnimationState 的 fade/playhead、Action/ZOrder 与 timeline cursor 在阶段 4
    ///   接入；具体轴的 pose/value blend 由任务 6 实现。
    /// - 阶段 4 的 Frame/Sound 与生命周期事件只缓冲到 RuntimeCtx；阶段 5 已由
    ///   `BaseFactory::advance_time` 在 clock 之后派发（本函数不 dispatch、不可重入）。
    ///
    /// 借用方案：字段级解构（`let Self { … } = self`）后各段只碰拆出的字段；
    /// `cache_frame_rate()` / `idx` 依赖 `&self`（`armature_data()` 读 data），在
    /// 解构前先算成局部量（值在一次 advance 内不变，data 不可变 F3.3）。
    ///
    /// # Panics
    /// - 骨骼父索引越界（`left.get(…)` 失败）：违反 F3.2 sortedBones 拓扑序
    ///   （父索引 < 子索引），属数据装配错误。
    /// - 插槽父骨索引越界（`bones.get(…)` 失败）：`Slot::init` 按名解析必成功
    ///   （Slot.ts:662 "Never;" 分支），越界同属数据错误。
    pub fn advance_time(&mut self, passed_time: f64, world: &mut RuntimeCtx<'_>) {
        if self.lock_update {
            return; // :296-298 重入/已 dispose 锁
        }
        self.lock_update = true; // :300 上锁（TS 中 :302/:306 的 warn-return 不解锁——
        // Rust 该两分支不可达，见方法文档偏差）

        // A seek or a new animation can reuse the same numeric frame index.
        // Invalidate before taking the snapshot used to skip unchanged poses.
        let last_frame = self.cache_frame_index;
        if self.animation.take_cache_frame_invalidation() {
            self.cache_frame_index = -1;
        }
        let mut prev_cache_frame_index = self.cache_frame_index;
        // 局部量预取：解构后 `self` 不可用（`cache_frame_rate()` 读 `armature_data()`）
        let cache_frame_rate = self.cache_frame_rate();
        let armature_idx = self.idx;
        let current_clock = self.clock;
        let data = self.data.as_ref();
        let armature_data = data
            .armatures
            .get(&self.armature_name)
            .expect("armature data not found (advance_time invariant)");
        let parent_inherit_time_scale = if self.inherit_animation {
            self.parent
                .and_then(|(parent_idx, _)| world.armature(parent_idx))
                .map(|parent| parent.animation.inherit_time_scale())
        } else {
            None
        };

        // 字段级解构借用（指南任务 6 借用策略）：避免 self 整体借用冲突
        let Self {
            lock_update,
            slots_dirty,
            z_order_dirty,
            z_index_dirty,
            alpha_dirty,
            alpha,
            global_alpha,
            parent,
            cache_frame_index,
            frame_cache,
            local_poses,
            bones,
            slots:
                SlotStorage {
                    entries: slots,
                    draw_order,
                },
            constraints,
            actions,
            animation,
            proxy,
            flip_x,
            flip_y,
            ..
        } = self;

        // ---- ② 更新动画（:312-313）----
        let mut active_cache = if frame_cache.animations.is_empty() {
            None
        } else {
            animation
                .cache_animation_name()
                .and_then(|name| frame_cache.animations.get_mut(name))
        };
        // A live state can leave the cache without changing clips. Invalidate
        // before advancing, even if a zero weight stops timeline evaluation.
        if active_cache.is_none() {
            // Resolve the last cached local transforms before a partial pose
            // updates its selected bones, while the previous rows are bound.
            if let Ok(frame) = usize::try_from(last_frame)
                && let Some(local) = local_poses.as_ref()
            {
                local.restore(bones, frame);
            }
            *cache_frame_index = -1;
        }
        {
            let mut animation_context = AnimationUpdateCtx {
                armature_idx,
                armature_data,
                bones,
                draw_order,
                slots,
                constraints,
                actions,
                cache_frame_index,
                frame_cache: active_cache.as_deref_mut().map(|rows| {
                    ActiveCache::new(
                        rows,
                        &mut local_poses.get_or_insert_with(Box::default).variants,
                        *flip_x,
                        *flip_y,
                    )
                }),
                alpha_dirty,
                slots_dirty,
                z_order_dirty,
                z_index_dirty,
                proxy: proxy.as_mut(),
            };
            animation.advance_time_with_context(
                passed_time,
                parent_inherit_time_scale,
                &mut animation_context,
                world,
            );
            if animation_context
                .frame_cache
                .is_some_and(|cache| cache.switched)
            {
                // A full loop or a flip may need a different row at the same index.
                prev_cache_frame_index = -1;
            }
        }
        if animation.take_cache_frame_invalidation() {
            *cache_frame_index = -1;
        }
        Self::process_child_animation_requests(animation, slots, draw_order, world);

        // ---- ③ 排序插槽（:315-326）----
        if *slots_dirty || *z_index_dirty {
            // Stable ties retain the previous draw order (D-4.29).
            draw_order.sort_by(|a, b| {
                let key = |id: SlotIdx| {
                    let slot = &slots[id.index()];
                    slot.z_index * 1000.0 + f64::from(slot.z_order)
                };
                key(*a).partial_cmp(&key(*b)).unwrap_or(Ordering::Equal)
            });
            for (rank, id) in draw_order.iter().enumerate() {
                let slot = &mut slots[id.index()];
                slot.draw_rank = rank;
                if *z_index_dirty {
                    slot.set_z_order(rank as i32);
                }
            }
            *slots_dirty = false; // :324
            *z_index_dirty = false; // :325
        }

        // ---- ④ alpha 传播（:328-339）----
        if *alpha_dirty {
            *alpha_dirty = false; // :329
            // :330 子骨架继承**父插槽**的 globalAlpha（不是父骨架，笔记 B3.6）；
            let parent_slot_alpha = match *parent {
                Some((p, s)) => world
                    .armature(p)
                    .and_then(|a| a.slots.get(s.index()))
                    .map_or(1.0, |slot| slot.global_alpha),
                None => 1.0,
            };
            *global_alpha = *alpha * parent_slot_alpha; // :330
            let armature_global_alpha = *global_alpha;

            // :332-334 骨骼 alpha——父索引 < 自身（F3.2 拓扑序）→ split_at_mut 左半取父；
            // 骨按创建序更新，父先于子被写入 global_alpha（与 TS 同序）
            for i in 0..bones.len() {
                let (left, right) = bones.split_at_mut(i);
                let cur = &mut right[0];
                let parent_bone = cur.parent.map(|p| {
                    left.get(p.index())
                        .expect("parent bone index out of range (F3.2 sortedBones order violated)")
                });
                cur.update_alpha(parent_bone, armature_global_alpha); // Bone.ts:334-341
            }

            // :336-338 插槽 alpha——父骨不可变借用（⑥ 的可变更新在后面分两阶段，
            // bones/slots 字段分离无冲突）
            for id in draw_order.iter() {
                let slot = &mut slots[id.index()];
                let parent_bone = bones
                    .get(slot.parent.index())
                    .expect("slot parent bone missing (F3.2 / Slot.ts:662 Never branch)");
                slot.update_alpha(parent_bone); // Slot.ts:374-381（可能置 color_dirty）
            }
        }

        // ---- ⑤⑥ 骨骼与插槽更新（:341-350）----
        if *cache_frame_index < 0 || *cache_frame_index != prev_cache_frame_index {
            let frame = usize::try_from(*cache_frame_index).ok();
            // On entry a hit skips even the one-shot reset axes. Restore
            // those local poses before a later miss recomputes a child from
            // its moving parent. Consecutive hits need only global matrices.
            if prev_cache_frame_index < 0
                && let Some(index) = frame
                && active_cache
                    .as_ref()
                    .is_some_and(|cache| cache.cached_frames[index])
                && let Some(local) = local_poses.as_ref()
            {
                local.restore(bones, index);
            }

            // 阶段 6：PathConstraint 预推进（官方在 root 的 Bone.update 内触发；
            // Rust 在骨循环前完成 root.updateByConstraint + path.update，
            // 随后 Bone.update 见 localDirty=false 保留矩阵。D-6.5）。
            for constraint in constraints.iter_mut() {
                if constraint.path.is_none() {
                    continue;
                }
                let root_idx = constraint.root.index();
                if root_idx >= bones.len() {
                    continue;
                }
                let (left, rest) = bones.split_at_mut(root_idx);
                let (root, tail) = rest
                    .split_first_mut()
                    .expect("root_idx < bones.len() → rest 非空");
                constraint.update_path(root, left, tail, slots, *flip_x, *flip_y);
            }

            // :343-345 骨骼——创建序 = sortedBones 拓扑序（F3.2）→ split_at_mut 顺序更新安全。
            // 三段拆分（阶段 3 约束收口）：left = [0,i) 父区、cur = i、tail = (i,n) 后段
            //（约束链骨/target 区，`Bone::update` 与 `constraint.rs` 模块文档借用方案表）
            for i in 0..bones.len() {
                let (left, right) = bones.split_at_mut(i);
                let (cur, tail) = right
                    .split_first_mut()
                    .expect("split_at_mut(i) 后右段非空（i < bones.len()）");
                cur.update(
                    *cache_frame_index,
                    left,
                    tail,
                    constraints,
                    &mut frame_cache.frames,
                    *flip_x,
                    *flip_y,
                );
            }

            // :347-349 插槽——父骨随槽变化 → 每槽构造一次 SlotUpdateCtx
            for id in draw_order.iter() {
                let slot = &mut slots[id.index()];
                let mut slot_ctx = SlotUpdateCtx {
                    parent: bones
                        .get(slot.parent.index())
                        .expect("slot parent bone missing (F3.2 / Slot.ts:662 Never branch)"),
                    bones,
                    actions,
                    armature: armature_idx,
                    clock: current_clock,
                    // TS 循环内读 `armature.cacheFrameRate`（Slot.ts:552）；data
                    // advance 期间不可变 → 解构前预取等价
                    cache_frame_rate,
                    cache_frames: &mut frame_cache.frames,
                };
                // A display controller can leave this slot on a different
                // display even while the rest of the clip uses a full pose.
                let slot_frame = frame.filter(|_| slot.display_controller.is_none());
                let pending = slot_frame.and_then(|index| {
                    let entry = active_cache.as_deref_mut()?.pending_slot(index, slot)?;
                    Some((entry, index))
                });
                slot.update(slot_frame.map_or(-1, |i| i as i32), &mut slot_ctx, world);
                if let Some((entry, index)) = pending
                    && let Some(row) = &slot.cached_frame_indices
                {
                    *entry = row[index];
                }
            }
            if let (Some(cache), Some(index)) = (active_cache, frame) {
                cache.finish_frame(index, bones, local_poses.get_or_insert_with(Box::default));
            }
        }

        // ---- ⑦ action 队列（:352-383）----
        if !actions.is_empty() {
            // 阶段 5 的 listener dispatch 发生在 clock 之后（BaseFactory::dispatch_events），
            // 不进入本循环；action 队列不会在迭代中被重入修改。
            for action in actions.iter() {
                if let Some(action_data) = action.action_data.as_ref() {
                    // :355-376 只处理 Play；非 Play 的 Frame/Sound 已在 TimelineState
                    // 更新时写入事件缓冲，不经 Armature action queue。
                    if action_data.action_type == ActionType::Play {
                        if let Some(slot_idx) = action.slot {
                            // :357-361 动作挂在插槽 → 播该槽的子骨架
                            if let Some(child_idx) = slots
                                .get(slot_idx.index())
                                .and_then(|slot| slot.child_armature)
                                && let Some(child_armature) = world.armature_mut(child_idx)
                            {
                                // fadeIn defaults (Animation.ts:568-570).
                                child_armature.animation.fade_in(&action_data.name);
                            }
                        } else if let Some(bone_idx) = action.bone {
                            // :363-372 挂在骨骼 → 该骨名下所有槽的子骨架
                            for id in draw_order.iter() {
                                let slot = &slots[id.index()];
                                if slot.parent == bone_idx
                                    && let Some(child_idx) = slot.child_armature
                                    && let Some(child_armature) = world.armature_mut(child_idx)
                                {
                                    child_armature.animation.fade_in(&action_data.name);
                                }
                            }
                        } else {
                            // :373-374 无目标 → 播自身
                            animation.fade_in(&action_data.name);
                        }
                    }
                }
                // :379 `action.returnToPool()`——Rust 不池化：action 随迭代结束 drop
                //（D-5.3；action 事件不逃出 advanceTime）
            }
            actions.clear(); // :382 `actions.length = 0`
        }
        Self::process_child_animation_requests(animation, slots, draw_order, world);

        // ---- ⑧ 解锁 + 通知代理（:385-386）----
        *lock_update = false; // :385
        proxy.db_update(); // :386 引擎侧渲染/提交（在解锁之后）
    }

    /// 对齐 `Armature.invalidUpdate(boneName, updateSlot)`（`armature/Armature.ts:406-432`）——
    /// 强制特定骨骼（或全体）及其拥有的插槽在下一帧重算变换/显示。
    ///
    /// 注：`Bone::invalid_update` **只置自身 `transform_dirty`**（Bone.ts:481-483，
    /// bone.rs 已核对）——不沿子骨传播；子骨靠 `Bone::update` 读父骨
    /// `children_transform_dirty` 链在下一帧间接变脏（`docs/guide/03-stage3.md`
    /// 3.3 转述的“沿子传播”与 TS 原文不符，以 TS 为准）。
    pub fn invalid_update(&mut self, bone_name: Option<&str>, update_slot: bool) {
        if let Some(bone_name) = bone_name.filter(|name| !name.is_empty()) {
            // :407 指名分支（`boneName !== null && length > 0`）
            if let Some(bone_idx) = self.get_bone(bone_name) {
                // :408-410
                self.bones[bone_idx.index()].invalid_update();

                if update_slot {
                    // :412-418 只脏该骨直接拥有的槽（`slot.parent === bone`）
                    for slot in self.slots.iter_mut() {
                        if slot.parent == bone_idx {
                            slot.invalid_update();
                        }
                    }
                }
            }
        } else {
            // :421 不指名（None 或空串）→ 全体
            for bone in self.bones.iter_mut() {
                bone.invalid_update(); // :422-424
            }

            if update_slot {
                for slot in self.slots.iter_mut() {
                    slot.invalid_update(); // :427-429
                }
            }
        }
    }

    /// 对齐 `Armature._onClear`（`armature/Armature.ts:122-181`）——arena dispose 路径
    /// （D-3.1：`dispose = on_clear + free.push`，factory 的 `dispose_armature` 调用）。
    ///
    /// 副作用顺序照抄：先逐对象清理（:123-153），再字段复位（:155-180）。
    /// 池语义偏差（D-3.1 / D-3.3，记 `model_mapping.md` §4）：
    /// Bone/Slot 的 `returnToPool` → `on_clear()` 复位后 `Vec::clear`（随 arena
    /// 回收 drop）；Constraint 现为 IK 真身（阶段 3 收口，F3.1 勘误）——`Vec::clear` +
    /// `Default` = 约束 `_onClear` 复位值（Constraint.ts:49-54/:84-91，constraint.rs
    /// `Default` 实现）；EventObject / Animation 的回池 → drop / `reset()`（见各行注释）。
    pub fn on_clear(&mut self) {
        // TS :123-124 先从 clock 摘除；arena owner 必须在调用 on_clear 前完成关系 detach。
        debug_assert!(
            self.clock.is_none(),
            "detach Armature from its clock before on_clear"
        );

        for bone in self.bones.iter_mut() {
            bone.on_clear(); // :127-129 `bone.returnToPool()`
        }

        for id in &self.slots.draw_order {
            self.slots.entries[id.index()].on_clear(); // :131-133 `slot.returnToPool()`（含显示对象销毁分发）
        }

        // :135-137 `constraint.returnToPool()`——Rust 无池：Constraint 随 clear drop
        //（TS `_onClear` 复位字段 → `Default` 同值，constraint.rs 方法文档）
        self.constraints.clear();

        // :139-141 `action.returnToPool()` → drop（D-4.1 池语义偏差）
        self.actions.clear();

        // :143-145 `_animation.returnToPool()` → `Animation._onClear()`.
        self.animation.on_clear();

        self.proxy.db_clear(); // :147-149 代理清场（引擎侧）

        // TODO 阶段 6（P1-5）：`:151-153` `_replaceTextureAtlasData.returnToPool()`
        // ——字段未落地。

        // :155-180 字段复位（逐行对齐 `_onClear` 默认值）
        self.inherit_animation = true; // :155
        self.user_data = None; // :156
        self.lock_update = false; // :158
        self.slots_dirty = true; // :159
        self.z_order_dirty = false; // :160
        self.z_index_dirty = false; // :161
        self.alpha_dirty = true; // :162
        self.flip_x = false; // :163
        self.flip_y = false; // :164
        self.cache_frame_index = -1; // :165
        self.runtime_cache_frame_rate = 0.0;
        self.frame_cache = FrameCache::default();
        self.local_poses = None;
        self.alpha = 1.0; // :166
        self.global_alpha = 1.0; // :167
        self.bones.clear(); // :168（成员已 on_clear；drop = 随 arena 回收）
        self.slots.clear(); // :169
        self.constraints.clear(); // :170（幂等照抄 :135-137 已清）
        self.actions.clear(); // :171（幂等照抄 :139-141 已清）
        // :172 `_armatureData = null`——Rust：`data: Arc` 保活（§4 数据销毁语义
        // 偏差），`armature_name` 清空使 `armature_data()` 不可达（≈ TS null 解
        // 引用崩溃；`Slot::on_clear` 清 `slot_name` 同款处理）。
        self.armature_name.clear();
        self.texture_atlas_name.clear();
        // :173 `_animation = null`——见上 :143-145（reset + 回指）。
        // :174 `_proxy = null`——Rust `Box<dyn>` 不可 null：`db_clear()` 已清场，
        // box 保活（D-3.1 偏差；复用走 `Armature::new` 重挂 proxy）。
        self.display = DisplayHandle::Null; // :175
        // TODO 阶段 6（P1-5）：`:176` `_replaceTextureAtlasData = null`、
        // `:177` `_replacedTexture = null`——字段未落地。
        // :178 `_dragonBones = null`：Rust 无该字段（D-5.1，runtime owner 在 BaseFactory）。
        // :179 `_clock = null` 已由 BaseFactory 的关系 detach 在 on_clear 前完成。
        self.parent = None; // :180
    }

    /// 对齐 `Armature.containsPoint(x, y)`（`armature/Armature.ts:451-459`）——
    /// 按当前（已排序）插槽顺序找首个命中自定义包围盒的槽。
    ///
    /// D-6.4：官方会更新 Slot 变换矩阵，Rust 需要 `&mut self`；返回值仍为 bool
    ///（TS 返回 Slot，Rust 阶段 3 签名保持不变）。
    #[must_use]
    pub fn contains_point(&mut self, x: f64, y: f64) -> bool {
        let Self {
            bones,
            slots:
                SlotStorage {
                    entries: slots,
                    draw_order,
                },
            ..
        } = self;
        for id in draw_order.iter() {
            let slot = &mut slots[id.index()];
            let Some(parent) = bones.get(slot.parent.index()) else {
                continue;
            };
            if slot.contains_point(x, y, parent) {
                return true;
            }
        }
        false
    }

    /// 对齐 `Armature.intersectsSegment(…)`（`armature/Armature.ts:490-574`）——
    /// 遍历插槽找线段与自定义包围盒的相交：A 交点取距起点最近、B 交点取最远。
    ///
    /// 签名偏差（骨架既定、任务 6 冻结）：TS 的 3 个可选出参对象
    /// （intersectionPointA/B、normalRadians）在 Rust 并成 8 个 f64——
    /// `(x_c, y_c)` / `(x_d, y_d)` 即 intersectionPointA / B，作为入参下传给槽
    /// （槽命中时覆写，Slot.ts:1004-1026）；normalRadians 无对应参数（阶段 6 扩
    /// 签名时补）。返回值 = TS `:573 return intSlotA` 的坐标化：首个（起点→终点
    /// 方向）命中槽的 A 交点；无命中 `None`。TS `:548-551`「A/B 出参均未提供 →
    /// 首个命中即 break」分支因 Rust 恒“提供”出参而不复刻。
    ///
    /// P1-3 已关闭：`Slot::intersects_segment`（`armature/slot.rs`）内部
    /// `BoundingBox::intersects_segment`（`model/bounding_box.rs`）已实现，本方法的
    /// 遍历/累计即 TS `:510-573` 的完整语义，不再恒 `None`。
    #[allow(clippy::too_many_arguments)] // TS 形参即 8 个坐标，照抄签名
    #[must_use]
    pub fn intersects_segment(
        &mut self,
        x_a: f64,
        y_a: f64,
        x_b: f64,
        y_b: f64,
        x_c: f64,
        y_c: f64,
        x_d: f64,
        y_d: f64,
    ) -> Option<(f64, f64)> {
        let is_v = x_a == x_b;
        let mut d_min = 0.0;
        let mut d_max = 0.0;
        let mut int_x_a = 0.0;
        let mut int_y_a = 0.0;
        let mut int_x_b = 0.0;
        let mut int_y_b = 0.0;
        let mut int_slot_a: Option<usize> = None;
        let mut int_slot_b: Option<usize> = None;

        let Self {
            bones,
            slots:
                SlotStorage {
                    entries: slots,
                    draw_order,
                },
            ..
        } = self;
        for (i, id) in draw_order.iter().enumerate() {
            let slot = &mut slots[id.index()];
            let Some(parent) = bones.get(slot.parent.index()) else {
                continue;
            };
            let mut point_a = Point { x: x_c, y: y_c };
            let mut point_b = Point { x: x_d, y: y_d };
            let intersection_count = slot.intersects_segment(
                x_a,
                y_a,
                x_b,
                y_b,
                parent,
                Some(&mut point_a),
                Some(&mut point_b),
                None,
            );
            if intersection_count.is_some_and(|count| count > 0) {
                // :510

                // :512-527 A 点：距起点距离最小者（竖直线段用 y 差，否则 x 差）
                let mut d = if is_v {
                    point_a.y - y_a
                } else {
                    point_a.x - x_a
                };
                if d < 0.0 {
                    d = -d;
                }
                if int_slot_a.is_none() || d < d_min {
                    d_min = d;
                    int_x_a = point_a.x;
                    int_y_a = point_a.y;
                    int_slot_a = Some(i);
                }

                // :530-546 B 点：距起点距离最大者（d 只用 x——原文如此，与 A 不对称）
                let mut d = point_b.x - x_a;
                if d < 0.0 {
                    d = -d;
                }
                if int_slot_b.is_none() || d > d_max {
                    d_max = d;
                    int_x_b = point_b.x;
                    int_y_b = point_b.y;
                    int_slot_b = Some(i);
                }
            }
        }

        // :555-571 TS 把累计值写回 intersectionPointA/B、normalRadians 出参——
        // Rust 返回值只承载 A 交点（B 点累计无出参可写，签名偏差见方法文档），
        // 读一次避免 dead-store 告警。
        let _int_b = (int_slot_b, int_x_b, int_y_b);

        // :573 `return intSlotA` → 首个命中槽的 A 交点
        int_slot_a.map(|_| (int_x_a, int_y_a))
    }
}
