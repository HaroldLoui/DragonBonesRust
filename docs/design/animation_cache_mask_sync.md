# 动画帧缓存、骨骼遮罩与 Bevy 同步优化方案

**评审基线**　`a0474174797aaa8baed5f70ba13c8af142238487`，2026-12-18。源码行号均以该提交为准。

**实施状态**　四项改动已在工作区实现，详见[第 8 节的实现说明与复测](#implementation)。第 1～6 节保留评审时的基线、独立原型和复现步骤。下文中的“基线”指上述提交，“原型”指应用实验补丁的副本。

**建议顺序**　先修复缓存和渲染的正确性问题，再分别优化遮罩刷新和 Bevy 同步。缓存策略有一处会影响与官方 JS 的兼容性，其余工作可以独立推进。

**原型结果**　基线有 8 个新增回归用例失败，实验原型全部通过。在三套仓库素材上，切换单骨遮罩并推进两帧的耗时下降 49%～58%。在无窗口场景中，100 组静止父子骨架的同步耗时下降 35.9%。两项测试的工作负载不同，收益不能相加。

| 优先级 | 工作 | 为什么做 | 完成信号 |
|---|---|---|---|
| P0 | [缓存适用条件](#cache) | 重播或循环时，旧权重、旧遮罩生成的矩阵可能被再次使用 | 通过 5 个缓存回归用例，普通完整姿势仍能命中缓存 |
| P0 | [Bevy 排序与显示切换](#render) | 静止角色改排序无效、子骨架缺少 Z 偏移、空槽恢复首帧错位 | 3 个无窗口用例在第一次同步后就得到正确变换 |
| P1 | [遮罩与时间轴刷新](#mask) | 递归查祖先和为每个目标重扫时间轴，开销随骨架变大 | 保留成员关系、约束状态和混合顺序，降低频繁切换的成本 |
| P1 | [Bevy 临时数据与查询](#sync) | 子骨架每帧分配，干净场景仍遍历插槽 | 父子骨架同步不再引入额外分配，稀疏场景也无明显回退 |

[实测数据与边界](#results) · [复现与验证](#verify) · [拆分提交与验收](#delivery)

<a id="cache"></a>

## 1. 让缓存只服务于能够复用的姿势

### 1.1 从现有调用链定位问题

上一轮已处理切换动画后索引写回的问题。这次即使索引与矩阵完全对应，只要生成该矩阵的播放条件不同，命中结果仍可能错误。

| 阶段 | 基线源码 | 现有行为 |
|---|---|---|
| 选择表 | [Animation::cache_animation_name](../../crates/dragonbones-core/src/animation/player.rs#L486) | 仅对宿主自己的单个动画状态返回动画名，排除其他数据源和调用方提供的动画定义。没有检查权重和遮罩。 |
| 绑定目标 | [Armature::advance_time](../../crates/dragonbones-core/src/armature/armature.rs#L552) · [AnimationFrameCache::bind](../../crates/dragonbones-core/src/armature/frame_cache.rs#L28) | 当前骨架以动画名找到缓存表，动画变脏时把相应索引绑定到骨骼和符合条件的插槽。 |
| 选择帧 | [AnimationState::advance_time_with_context](../../crates/dragonbones-core/src/animation/animation_state.rs#L519) | 淡入完成且缓存速率大于零时量化时间。相同帧号可以跳过时间轴更新，历史命中可以跳过骨骼时间轴求值。 |
| 读取与发布 | [骨架更新循环](../../crates/dragonbones-core/src/armature/armature.rs#L658) · [finish_frame](../../crates/dragonbones-core/src/armature/frame_cache.rs#L81) | 骨骼和插槽用偏移读取矩阵。首次计算时先写偏移，最后发布命中标记。 |

当前表能区分骨架实例、动画和帧，无法区分“同一帧以满权重作用于全部骨骼”和“同一帧只作用于手部”。反过来，局部播放首次填表后也会影响后续完整播放。只在切换动画时清理帧号，解决不了同一状态循环后命中旧帧的问题。

### 1.2 两根骨骼即可复现

用以下 JSON 构造一个完全静态的测试骨架。两个动画各长 24 帧，没有图集、插值、约束或渲染依赖。这样可以排除采样时间与浮点误差的干扰。

```json
{
  "name": "PoseFixture",
  "version": "5.5",
  "frameRate": 24,
  "armature": [{
    "name": "actor",
    "type": "Armature",
    "frameRate": 24,
    "bone": [{"name": "root"}, {"name": "hand", "parent": "root"}],
    "animation": [
      {"name": "pose", "duration": 24, "playTimes": 0, "bone": [
        {"name": "root", "translateFrame": [{"x": 20, "duration": 24}]},
        {"name": "hand", "translateFrame": [{"x": 40, "duration": 24}]}
      ]},
      {"name": "neutral", "duration": 24, "playTimes": 0, "bone": [
        {"name": "root", "translateFrame": [{"x": 0, "duration": 24}]},
        {"name": "hand", "translateFrame": [{"x": 0, "duration": 24}]}
      ]}
    ]
  }]
}
```

1. 分别建立两份独立的 `BaseFactory`，各自解析、构建 `actor`，使用 `NullArmatureProxy` 并挂到根时钟。一份保持默认关闭缓存，另一份调用 `set_armature_cache_frame_rate(id, 24.0)`。缓存速率初始化后有早退逻辑，使用两个实例可以避免互相污染。
2. 在同一实例内依次播放 `pose → neutral → pose`。每段开始先调用 `animation.reset()`，用 `play_config` 设置 `fade_in_time = 0.0`、`play_times = 0`、指定权重和遮罩。中间段始终满权重、无遮罩。
3. 每段只推进 `1.0 / 24.0` 秒。按骨骼名取 `global_transform_matrix.tx`，依次记录 `[root, hand]`。中间段应为 `[0, 0]`。
4. 比较最后一段。满权重时手部的世界横坐标为 `20 + 40 = 60`。半权重时为 `10 + 20 = 30`。仅选中手部时，根骨保持中间段的位置，结果为 `[0, 40]`。

| 第一次 pose | 第二次 pose | 关闭缓存 | 基线 Rust 与 JS 开缓存 | 原型开缓存 |
|---|---|---|---|---|
| 满权重 | 仅 hand | `[0, 40]` | `[20, 60]` | `[0, 40]` |
| 仅 hand | 满权重 | `[20, 60]` | `[0, 40]` | `[20, 60]` |
| 满权重 | 半权重 | `[10, 30]` | `[20, 60]` | `[10, 30]` |
| 半权重 | 满权重 | `[20, 60]` | `[10, 30]` | `[20, 60]` |
| 满权重 | 满权重 | `[20, 60]` | `[20, 60]` | `[20, 60]` |

还有一个不调用 `reset()` 的回归用例。只启动一个循环状态，依次经 [set_weight](../../crates/dragonbones-core/src/animation/animation_state.rs#L698) 设置 `1.0 → 0.5 → 1.0 → 0.75 → 1.0`，每档推进 48 次，总共 240 次。基线在从零计数的第 48 步首次与关闭缓存的结果不一致。刚启动时仅改一次权重、随后进入未缓存的新帧可以通过，故单测首帧不足以覆盖该问题。

### 1.3 缓存策略与兼容性决策

**推荐以姿势正确性为默认目标。** 在这个固定姿势用例中，开关缓存应得到相同结果。仓库锁定的 DragonBonesJS `64b6c69` 在前四组场景中会复用旧矩阵。若正式采用原型策略，需要明确记录这项行为差异，并保留 JS 的原始观测值作为对照。

| 方案 | 做法 | 成本与适用范围 |
|---|---|---|
| 保留现有兼容行为 | 继续按动画名和帧号复用 | 与本次 JS 对照一致，但遮罩或权重变化仍可能命中旧姿势。适用于明确依赖该表现的现有内容。 |
| 限制缓存适用范围，原型采用 | 特殊播放状态退出通用缓存，恢复普通播放后再次使用完整姿势表 | 不增加缓存维度。局部播放需要实际求值，性能应单独测量。 |
| 对姿势变体分别建表 | 为可稳定标识的少数变体建立独立表，明确定义淘汰策略 | 连续权重、任意遮罩组合和残留姿势会显著增加状态空间。本轮没有实现。 |

原型在已有的身份检查上追加以下条件。`has_bone_mask()` 是原型内部辅助方法。

```rust
if state.weight != 1.0
    || state.has_bone_mask()
    || state.additive
    || !state.reset_to_pose
{
    return None;
}
```

- 只对完整权重使用缓存。权重接近 1 但不同于 1 时也绕过，避免近似比较把不同姿势合并。
- 非空遮罩一律绕过，即使当前恰好覆盖所有骨骼。`additive` 与 `reset_to_pose = false` 是保守保护条件，正式合入前还需单独验证。
- 未选到有效表时把 `cache_frame_index` 置为 `-1`，防止同编号旧帧让骨骼和插槽更新被提前跳过。不要在绕过期间把局部姿势写进通用表。
- 重新进入缓存时，确认当前状态的来源与绑定行一致。需覆盖“刚启动就是半权重”“绕过期间切换动画”“清空遮罩后恢复同帧”“多状态淡出后剩一个状态”。保留默认皮肤判断、实例隔离和写回后发布的顺序。
- **时间量化是另一项可观察行为。** 当前实现先更新动作轴，再按两倍缓存速率量化时间，随后更新 Z 序。原型绕过缓存时也绕过对应量化。动态曲线、事件跨帧和 Z 序仍需分别验证。不能把固定姿势的精确相等推广为不同采样率下全部动态矩阵逐帧相等。

<a id="render"></a>

## 2. 修正 Bevy 当帧的排序和变换

### 2.1 复现三个独立问题

使用无窗口 `App`，保留 `DragonBonesPlugin` 的调度顺序。可复用 [child_armature.rs](../../crates/dragonbones-bevy/tests/child_armature.rs) 的父子骨架结构。父骨架只有一个根骨和一个显示子骨架的槽，子骨架也只有一个根骨和一个图片槽。将图片显示对象的本地 X 偏移设为 13。先执行一次完整 `app.update()` 完成装配，后续用 `world_mut().run_schedule(PostUpdate)` 单独触发同步。

| 用例 | 操作与判定 | 基线实测 | 原型 |
|---|---|---|---|
| B1 静止时改排序 | 创建两组父子骨架，开启 `skip_clean_armatures`。姿势稳定后把 `armature_z_step` 从 0 改为 0.5。检查第二个顶层骨架的槽。 | 该次运行顶层索引为 2，预期 Z 从 0 变为 1，实际仍为 0 | Z 为 1 |
| B2 子骨架跟随父槽 | 关闭跳过干净骨架的优化，以排除脏检查影响。设置相同的排序步长，比较 `DragonBonesChildArmature.parent_slot` 对应实体和子根的 Z。 | 父槽为 1，子根为 0 | 两者均为 1 |
| B3 空槽恢复 | 记录子图片槽初始 X。先把显示索引设为 -1，再恢复为 0。每次调用 `factory.advance_one(id, 0.0)` 后只跑一次 `PostUpdate`。 | 显示类型已经恢复为 `Local`，X 仍为 0 | 同一帧 X 恢复为 13 |

实际断言应按返回的 `ArmatureIdx` 计算预期值，不要依赖索引恒为 2。B1、B2 使用非零父索引才能区分是否漏加偏移。B3 需要同时检查显示类型和坐标，且不能用额外一帧掩盖错误。测试中的 `advance_one` 直接推进指定骨架，根时钟的 `advance_time(0.0)` 会跳过成员。

### 2.2 让父槽、子根和脏检查共享同一个变换

[当前子根计算](../../crates/dragonbones-bevy/src/sync.rs#L175) 只叠加了父槽的绘制顺序。[当前脏检查](../../crates/dragonbones-bevy/src/sync.rs#L235) 比较根变换、姿势哈希和可见性。顶层排序偏移要到[逐槽写入时](../../crates/dragonbones-bevy/src/sync.rs#L293)才加上，前两处看不到它。这解释了为什么强制全量同步能掩盖 B1，却仍然会出现 B2。

建议在解析顶层根时，复制其仿射矩阵并把排序偏移加到副本的 Z 上。后续所有计算使用这个副本。保留用户设置的根实体 `Transform` 和 `GlobalTransform`，避免跨帧累加。

```text
顶层有效 Z = 根实体世界 Z + armature_z_step × 顶层 ArmatureIdx
父槽世界 Z = 顶层有效 Z + slot_z(父槽 draw_rank)
子根世界 Z = 父槽世界 Z
子槽世界 Z = 子根世界 Z + slot_z(子槽 draw_rank)
```

[slot_z](../../crates/dragonbones-bevy/src/math.rs#L74) 在基线中为 `draw_rank × 0.001`。跨层递归时，每个槽只加自身的绘制顺序。子骨架不能再次乘以自己的 `ArmatureIdx`。`SlotIdx` 标识存储位置，`draw_rank` 决定绘制次序，二者不可互换。

- 将有效根矩阵用于 `ArmatureBinding.last_root` 比较。排序资源改变后，只要输出 Z 有变化，骨架就会进入更新集合。
- 子根的 X、Y、旋转和缩放仍通过父有效矩阵乘以父槽矩阵得到。可见性同时受到父级、父骨骼、插槽显示、插槽可见性和当前选中的子骨架影响。
- 维持 [SyncTransforms 调度约束](../../crates/dragonbones-bevy/src/runtime.rs#L411)。在 Bevy 传播变换之后写入结果，供后续可见性和包围盒计算使用。不要把排序步长写回游戏逻辑的根坐标。

### 2.3 先确定当前几何空间，再写世界矩阵

[基线先读取 visual.kind](../../crates/dragonbones-bevy/src/sync.rs#L286)，随后才在[网格重建分支](../../crates/dragonbones-bevy/src/sync.rs#L402)更新它。若下一帧姿势没有变化，脏检查还可能一直跳过这次错位的槽。

正式实现应保证每个脏槽按以下顺序处理。

1. 根据当前显示数据和图集页解析贴图、尺寸、混合模式和可见性。
2. 根据显示帧、内容版本和图集变化判断是否重建网格。需要重建时更新 `visual.kind`、网格和蒙皮数据，否则按现有分支更新顶点。
3. 根据[最新的 SlotRenderKind](../../crates/dragonbones-bevy/src/render.rs#L18)选择坐标空间。`Local` 采用有效根矩阵乘以槽矩阵。`ArmatureSpace` 的顶点已在骨架空间中，只应用有效根矩阵。`Empty` 使用有效根矩阵并保持正确隐藏状态。
4. 写入 `有效根 Z + slot_z(draw_rank)`，再调用 [write_global_transform](../../crates/dragonbones-bevy/src/math.rs#L25)。颜色和材质缓存继续按自身条件更新，避免同帧重复重建。

除 B3 外，合入前还应补测 `Local ↔ ArmatureSpace`、非单位根缩放、父槽隐藏、多个候选子骨架切换、跨图集替换，以及连续两帧静止时结果是否保持正确。

<a id="mask"></a>

## 3. 骨骼遮罩与时间轴刷新

### 3.1 成本来自哪几次扫描

[AnimationState 的遮罩接口](../../crates/dragonbones-core/src/animation/animation_state.rs#L717) 用 `Vec<String>` 保存名称。假设骨骼数为 B，插槽数为 S，遮罩名称数为 M，最大骨骼深度为 H，参与刷新的时间轴总数为 T。

- 递归添加时，每个候选骨骼都可能做一次名称线性搜索，再沿 [Bone::contains](../../crates/dragonbones-core/src/armature/bone.rs#L963) 回溯祖先。深链和大遮罩会放大这两项成本。
- 递归移除时，循环里反查骨名并多次 `Vec::remove`，每次都可能搬移后续元素。
- [refresh_targets](../../crates/dragonbones-core/src/animation/timeline_states/rebuild.rs#L389) 为活动骨骼和插槽分别建立集合，随后又为每个目标调用 [bone_has_timeline](../../crates/dragonbones-core/src/animation/timeline_states/rebuild.rs#L453) 或 `slot_has_timeline`。目标查重最坏需要约 `(B + S) × T` 次比较。

### 3.2 保持公开语义，改变内部表示

原型让普通、未使用遮罩的状态保持 `None`。首次操作或配置中包含遮罩时，才分配一个 `Box<BoneMask>`。核心字段如下。

```rust
struct BoneMask {
    names: rustc_hash::FxHashMap<String, usize>,
    descendants: Vec<bool>,
}
```

`names` 保存名称及出现次数。调用者可以在 `AnimationConfig.bone_mask` 放入重复名称，旧的非递归移除一次只删一个。直接换成集合会改变这个结果。来自运行时接口的重复添加仍保持幂等。`descendants` 只作临时标记，保留容量供下一次递归查询使用。

| 操作 | 必须保持的行为 |
|---|---|
| 查询空遮罩 | 表示所有骨骼均允许，包括按未知名字查询的现有返回值。 |
| 添加未知骨骼 | 保持原状态。 |
| 递归添加 | 加入目标骨及其全部后代，保留原有其他分支。 |
| 非递归移除 | 只移除目标名称的一次出现，最后一个名称消失后遵循空遮罩语义。 |
| 递归移除 | 先处理目标本身。剩余名单非空时删掉其后代，剩余名单为空时生成目标子树之外的允许名单。 |
| 清空 | 恢复全体允许，不能让上次子树标记参与下次结果。 |

骨架装配保证父索引小于子索引。递归选择可在创建顺序上进行一次前向遍历，根节点标记为真，其他骨骼继承父节点的标记。这样子树标记只需要 `O(B)` 时间。公开 API 仍接收 `&[Bone]`，正式实现需明确对自建、非拓扑顺序切片的处理。原型依赖正常装配顺序。

### 3.3 刷新时线性记录目标状态

原型使用一段长为 `B + S` 的状态数组，按骨骼数量用 `split_at_mut` 分成两段。每个目标有三个状态。

| 状态 | 含义 | 后续动作 |
|---|---|---|
| `Inactive` | 已被遮罩排除 | 移除该目标的旧轴 |
| `Missing` | 允许播放，但尚未找到现存轴 | 扫描结束后按需创建 |
| `Present` | 允许播放且至少保留一条轴 | 保留该目标的全部现有轴及其游标 |

先按名称判断骨骼是否活动，再按父骨的活动状态标记插槽。随后对骨骼、骨骼混合、插槽、插槽混合四组时间轴做 `retain`，同时把保留目标标记为 `Present`。最后按骨骼创建顺序和插槽 `draw_order` 为 `Missing` 目标建轴。

在名称查找均摊为常数的前提下，目标筛选和查重趋近 `O(B + S + T)`。该估算不含新时间轴的分配、曲线数据读取和实际播放推进。原型每次刷新仍会创建状态数组，后续可根据分配计数评估是否复用。不能把“重复添加已有遮罩零分配”推广为“所有遮罩变更零分配”。

[TimelineDirty](../../crates/dragonbones-core/src/animation/animation_state.rs#L43) 的语义必须保持。`RefreshTargets` 只刷新受影响的骨骼和槽轴，不能重置约束轴、动作轴或子动画状态，`RebuildAll` 仍执行完整重建。保持相邻同骨骼轴共享混合预算以及现有轴的相对顺序。

<a id="sync"></a>

## 4. Bevy 同步的工作量与缓冲区复用

### 4.1 先消除跨帧重复分配

[SyncScratch](../../crates/dragonbones-bevy/src/sync.rs#L63) 已经是 Bevy 的 `Local`。仍有三个操作让子骨架同步反复分配或重复遍历。

| 位置 | 基线行为 | 原型做法 |
|---|---|---|
| [父槽定位](../../crates/dragonbones-bevy/src/sync.rs#L140) | 每帧构造 `wanted: HashSet<Entity>`，再枚举所有槽 | 使用 [DragonBonesChildArmature.parent_slot](../../crates/dragonbones-bevy/src/runtime.rs#L111) 调用 `slots.get(entity)`，并核对槽所属的父骨架 |
| [解析子链接](../../crates/dragonbones-bevy/src/sync.rs#L153) | `mem::take(child_links)` 取走原向量，按层创建新的 `Vec::with_capacity`，结束后容量没有归还 | `child_links.clear()` 后填充，循环使用 `retain` 就地保留仍在等父级的条目 |
| [脏骨架判定](../../crates/dragonbones-bevy/src/sync.rs#L235) | 即使关闭跳过优化也计算姿势哈希。所有骨架干净时，仍会枚举每个槽再判断是否跳过。 | 只在启用跳过优化时计算哈希。完成根节点同步和脏判定后，如果没有脏骨架就结束本次槽同步。 |

`retain` 的一轮中，父级已解析的链接立即计算并移出队列。父级暂未解析的链接保留到下一轮。父槽不存在、所属骨架不匹配或槽号已失效的链接不能沿用旧结果。若一整轮没有进展就停止，避免无效层级造成死循环。多层树仍可能遍历若干轮，不能假设 ECS 查询顺序天然是父先子后。

### 4.2 用稳定索引保存本帧结果

在每个同步系统的 `Local` 中保存以下工作区。按 `ArmatureIdx` 直接访问内部数组，Bevy 实体仍通过查询校验。

```rust
#[derive(Default)]
struct SyncScratch {
    child_links: Vec<(ArmatureIdx, ArmatureIdx, Entity)>,
    resolved: Vec<Option<(Affine3A, bool)>>,
    dirty: Vec<bool>,
    touched: Vec<usize>,
}
```

`child_links` 的三个字段依次是子骨架、父骨架和父槽实体。`resolved` 存放有效变换与可见性，`None` 表示本帧尚未解析。`dirty` 记录是否需要同步槽。`touched` 只记录本帧访问过的索引。

```mermaid
flowchart TD
    A[清理上帧访问过的索引] --> B[按当前骨架表长度调整缓冲区]
    B --> C[写入顶层有效变换并收集子链接]
    C --> D[按父槽实体解析子根变换和可见性]
    D --> E[写回子根并判定骨架是否变脏]
    E --> F{存在脏骨架吗}
    F -->|否| G[结束本次槽同步]
    F -->|是| H[仅处理脏骨架所属的槽]
    H --> I[确认贴图和本帧网格类型]
    I --> J[写世界变换、可见性和材质]
```

每帧先 `drain(..)` 上帧的 `touched`，将相应 `resolved[i]` 和 `dirty[i]` 恢复为空和假，再调整数组长度。先清理后缩短，避免旧索引越界。顶层和子根都登记到 `touched`，本帧找不到父级时也不能复用旧矩阵。

**索引复用的风险**　[骨架槽号可被回收](../../crates/dragonbones-core/src/factory/base_factory.rs#L952)，`ArmatureIdx` 不能独自证明对象身份。读取前检查下标、骨架是否仍在、父槽的归属和当前显示的子骨架。正式实现还应测试同帧销毁和重建、父根单独消失、跨帧复用相同槽号。工作区不能持有跨帧的 ECS 借用。

**内存取舍**　数组长度取决于骨架槽位总数，容量可能保留历史峰值。`touched` 解决了每帧清空整个数组的 CPU 开销，不能回收已保留的容量。若实测长时间处于高峰值、低存活率状态，可考虑在场景卸载时收缩，或在该类场景保留紧凑映射。不要每帧调用 `shrink_to_fit`。

### 4.3 保留的行为约束

- [armature_pose_hash](../../crates/dragonbones-bevy/src/hash.rs#L109) 继续覆盖绘制顺序、矩阵、可见性、颜色、混合、变形和蒙皮相关输入。当前原型仍要遍历骨骼和槽计算哈希，静止场景仍有这部分成本。
- `skip_clean_armatures = false` 时每帧同步并使旧的 `last_root`、`last_pose`、`last_visible` 失效。重新打开优化时先做一次完整同步。
- 只有图集句柄或尺寸变化时才克隆新的图片句柄。保留共享材质的 acquire/release 配对、独立色偏材质、换装后的网格重建和蒙皮顶点更新。
- 零脏骨架的提前返回只结束 `sync_dragonbones` 的逐槽阶段。不能跳过子根的必要写回，也不能阻断后续的 [骨骼挂点同步](../../crates/dragonbones-bevy/src/sync.rs#L508)。

<a id="results"></a>

## 5. 实测数据与解释边界

**环境**　Linux x86-64，AMD Ryzen 7 6800H，Rust 1.100.1，Bevy 0.20。优化构建，进程固定在逻辑 CPU 6。每轮打乱候选版本运行次序，剔除第 0 轮，再分别取各版本耗时中位数。变化率为 `(原型中位数 / 基线中位数 − 1) × 100%`。下表显示四舍五入后的值，负数表示耗时降低。

计时与分配计数分开运行。计数包含分配和重新分配，字节数按申请量及扩容增量统计。它不能代表常驻内存或峰值内存。所有数字是本机对照，用于判断改动方向，不作为其他硬件的硬性耗时门槛。

### 5.1 Core 遮罩

使用 [Core 基准素材](../../crates/dragonbones-core/benches/common/mod.rs) 中的 Dragon / walk、PlantAnimate / Shoot、Rooster_Ani / rooster_eat_anim。每个实例先循环播放并预热 24 帧，递归加入第一根骨骼，再推进一帧。三套素材分别覆盖 19、29、63 根骨骼。

主场景 `toggle` 的一次操作包括非递归移除最后一根骨骼、推进 1/60 秒、重新加入该骨骼、再推进 1/60 秒。取 11 轮中位数。计时覆盖两次动画推进，**不能当作普通播放每帧的加速比例**。

| 素材 | 每轮操作数 | 基线 μs/次 | 原型 μs/次 | 耗时变化 | 每次分配次数 |
|---|---:|---:|---:|---:|---:|
| Dragon | 200 | 9.918 | 5.027 | -49.3% | 20 → 6 |
| PlantAnimate | 200 | 14.841 | 6.709 | -54.8% | 22 → 5 |
| Rooster_Ani | 200 | 23.153 | 9.734 | -58.0% | 22 → 5 |
| 合成链 64 根 | 128 | 23.589 | 4.605 | -80.5% | 14 → 4 |
| 合成链 256 根 | 32 | 254.420 | 17.060 | -93.3% | 18 → 4 |
| 合成链 1,024 根 | 8 | 3,549.255 | 73.980 | -97.9% | 22 → 4 |

- 合成链中除根骨外的每根骨骼都依赖前一根，所有骨骼都有平移轴，专门放大深度和目标查重成本。1,024 根的数字只适用于这项压力测试。
- 在 1,024 根链上，递归重复添加已有遮罩从约 1,457 μs 降到 9.3 μs，两版均为零分配。主要收益来自减少查找。
- 清空后重新添加全体骨骼时，名称仍需重新持有。PlantAnimate 的该项仅下降 2.4%，两版每次均分配 29 次。若业务总是重建整张名单，不能套用 `toggle` 的收益。

### 5.2 Bevy 无窗口 CPU 同步

基准沿用 [sync.rs](../../crates/dragonbones-bevy/benches/sync.rs) 的无窗口装配方式。每个场景先预热 40 次，再测 360 次，取 9 轮中位数。静止场景只运行 `PostUpdate`，播放场景先运行 `BaseFactory::advance_time(1/60)`，再运行 `PostUpdate`。下表含调度开销，未减去空场景。

| 场景 | 基线 μs/次 | 原型 μs/次 | 耗时变化 |
|---|---:|---:|---:|
| 空场景 | 10.539 | 10.615 | +0.7% |
| 1 个静止 Dragon | 11.248 | 11.076 | -1.5% |
| 100 个静止 Dragon | 76.070 | 66.003 | -13.2% |
| 100 个播放中的 Dragon | 391.935 | 325.015 | -17.1% |
| 100 个 Dragon，强制全量同步 | 282.831 | 173.768 | -38.6% |
| 100 组父子骨架 | 42.319 | 27.139 | -35.9% |
| 50 个播放中的 Rooster_Ani | 457.859 | 435.344 | -4.9% |
| 1,024 组父子骨架销毁至只剩 1 组 | 11.124 | 10.802 | -2.9% |

100 组父子骨架共 200 个骨架实例，只运行同步。Dragon 和 Rooster_Ani 播放测试分别使用 `stand` 和 `rooster_idle_anim`。强制全量同步场景使用静止角色并关闭 `skip_clean_armatures`。Rooster_Ani 包含加权网格，改动没有消除 CPU 蒙皮成本。结果不包含 GPU、实际绘制、窗口事件和完整游戏逻辑，不能直接换算为游戏 FPS。

### 5.3 为什么保留 touched

创建 1,024 组父子骨架，销毁到只剩一组，执行两次完整更新清理。此时仅有 2 条绑定，Core 骨架表仍有 2,048 个槽位。单纯换成索引数组并每帧全部清空，耗时从 11.124 μs 上升到 12.007 μs，约增加 7.9%。只清理访问过的位置后为 10.802 μs。这个场景与密集场景同样值得保留。

### 5.4 分配对照

为了隔离 Bevy 调度器自身的分配，另用单线程 `PostUpdate` 执行器计数。以下是一轮预热后 240 次同步的总量，与 5.2 的默认调度器计时分开解读。

| 场景 | 基线分配次数 | 原型分配次数 | 基线申请字节 | 原型申请字节 |
|---|---:|---:|---:|---:|
| 空场景 | 0 | 0 | 0 | 0 |
| 1 组父子骨架 | 720 | 0 | 41,280 | 0 |
| 10 组父子骨架 | 1,200 | 0 | 188,160 | 0 |
| 100 组父子骨架 | 1,920 | 0 | 1,593,600 | 0 |
| 100 个播放中的 Dragon | 608 | 608 | 125,984 | 125,984 |
| 50 个播放中的 Rooster_Ani | 209 | 209 | 5,408,096 | 5,408,096 |

父子骨架场景消除的是同步阶段的重复分配。播放中的两组角色仍有分配，本次没有把它们归因到具体的网格、事件或资源系统。后续应先采集分配调用栈，再决定是否调整这些路径。

<a id="verify"></a>

## 6. 复现、对照与验证

### 6.1 只有仓库时如何复现

下面的步骤足以单独复现满权重切到半权重的问题，不要求持有实验补丁。示例在临时副本里运行。从项目根目录启动 Bash，保留同一个终端会话。

```bash
ROOT="$(git rev-parse --show-toplevel)"
LAB="$(mktemp -d)"
mkdir -p "$LAB/work"
git -C "$ROOT" archive a047417 Cargo.toml Cargo.lock rust-toolchain.toml crates assets testdata tools \
  | tar -x -C "$LAB/work"
cd "$LAB/work"
```

将 1.2 节的 JSON 保存为 `crates/dragonbones-core/tests/pose_fixture.json`。把以下代码保存为同目录的 `cache_probe.rs`。

```rust
use dragonbones_core::armature::NullArmatureProxy;
use dragonbones_core::factory::BaseFactory;
use dragonbones_core::model::AnimationConfig;

fn replay(cache: bool) -> [f64; 2] {
    let input = serde_json::from_str(include_str!("pose_fixture.json")).unwrap();
    let mut factory = BaseFactory::new();
    factory.parse_dragon_bones_data(&input, "fixture").unwrap();
    let id = factory
        .build_armature(
            "actor",
            "fixture",
            "",
            "",
            Box::new(NullArmatureProxy::new()),
        )
        .unwrap();
    factory.attach_armature(factory.root_clock(), id).unwrap();
    if cache {
        factory.set_armature_cache_frame_rate(id, 24.0);
    }

    for (name, weight) in [("pose", 1.0), ("neutral", 1.0), ("pose", 0.5)] {
        let animation = &mut factory.armature_mut(id).animation;
        animation.reset();
        let mut config = AnimationConfig {
            animation: name.into(),
            play_times: 0,
            fade_in_time: 0.0,
            weight,
            ..Default::default()
        };
        animation.play_config(&mut config).unwrap();
        factory.advance_time(1.0 / 24.0);
    }

    let arm = factory.armature(id);
    ["root", "hand"].map(|name| {
        let bone = arm.get_bone(name).unwrap();
        arm.bones[bone.index()].global_transform_matrix.tx
    })
}

#[test]
fn half_weight_must_not_read_a_full_weight_frame() {
    let reference = replay(false);
    assert_eq!(reference, [10.0, 30.0]);
    assert_eq!(replay(true), reference);
}
```

运行 `cargo test --locked -p dragonbones-core --test cache_probe`。基线预期在第二条断言失败，左值为 `[20.0, 60.0]`，右值为 `[10.0, 30.0]`。实现推荐策略后应通过。要复现手部遮罩场景，将最后一段权重改回 1.0，只给最后一段设置 `config.bone_mask = vec!["hand".into()]`，并把期望改为 `[0.0, 40.0]`。

### 6.2 使用本轮实验包重跑完整对照

随审查结果提供的 `review-a047417.zip` 是可选实验材料。仓库基线没有下面的新增测试目标和实验基准。没有压缩包时，可按第 1、2 节的输入和断言在仓库已有测试旁添加等价用例。

| 实验材料 | 用途 |
|---|---|
| `regressions.patch` | 增加 Core 缓存用例、随机遮罩等价性用例和 Bevy 同步用例 |
| `prototype.patch` | 本轮组合原型，涉及 Core 缓存、遮罩和 Bevy 同步 |
| `benchmarks.patch` | 注册 `mask_review`、`sync_review` 两个独立基准 |
| `mask-reference.mjs`、`js-observed.json` | 用锁定 JS 重放 5 组切换，保存原始观测 |
| `summary.csv`、`core-times.csv`、`bevy-times.csv`、`bevy-st.csv`、`stats.py` | 汇总、分轮计时、单线程分配对照和统计脚本 |

复制第 6.1 节的第一个 Bash 代码块，创建一份新的干净副本。此处不用添加 `cache_probe.rs`，这样测试数量与本轮记录一致。将 `ARCHIVE` 设为实验包的绝对路径。下面命令分别应用测试、原型和基准，无需改动原仓库。

```bash
unzip -q "$ARCHIVE" -d "$LAB/experiment"
E="$LAB/experiment"
cd "$LAB/work"
git apply --no-index --check "$E/regressions.patch" "$E/prototype.patch" "$E/benchmarks.patch"
git apply --no-index "$E/regressions.patch"
```

先在原版执行以下两条测试。它们会返回失败状态，预期的失败项见第 6.3 节。保留输出，检查失败原因是否来自姿势或变换断言。

```bash
cargo test --locked -p dragonbones-core --test cache_variants --test mask_equivalence --no-fail-fast
cargo test --locked --release -p dragonbones-bevy --test sync_review
```

再应用原型并验证。

```bash
git apply --no-index "$E/prototype.patch"
cargo fmt --all --check
cargo clippy --locked --release -p dragonbones-core -p dragonbones-bevy --lib --tests -- -D warnings
cargo test --locked --release -p dragonbones-core -p dragonbones-bevy --no-fail-fast
```

如需实时 JS 对照，准备原仓库锁定的子模块 `64b6c69ae35777c2404be68c9192e2c56906079e` 和 Node.js。实验使用 Node.js 26.14.0。若原仓库尚未初始化该子模块，可在完整检出中执行 `git submodule update --init -- DragonBonesJS`。临时副本使用 [dbharness.mjs](../../tools/dbharness.mjs) 读取其中的 Pixi 8.x bundle。

```bash
cd "$LAB/work"
mkdir -p DragonBonesJS/Pixi/Demos/8.x/libs/dragonBones
BUNDLE=DragonBonesJS/Pixi/Demos/8.x/libs/dragonBones/dragonBones.js
cp "$ROOT/$BUNDLE" "$BUNDLE"
cp "$E/mask-reference.mjs" tools/
node tools/mask-reference.mjs
DB_CORPUS_DIRS="$PWD/assets" DB_CORPUS_PARITY=40 \
  cargo test --locked --release -p dragonbones-core --test corpus_audit -- --ignored
```

JS 控制台还会输出版本横幅。只比较以 `{` 开头的 5 行 JSON，分别核对 `pair`、`cache` 和 `uncached`。若脚本无法运行，应将实时 JS 对照标记为未执行。素材审计要核对 `target/corpus_audit/report.md` 的“一致 / 不一致 / 跳过”三列，防止把缺少 JS 导致的跳过当作通过。

### 6.3 回归用例汇总

| 实验目标 | 用例 | 基线 | 原型 |
|---|---|---|---|
| `cache_variants` | `mask_after_full`、`full_after_mask` | 2 失败 | 2 通过 |
| `cache_variants` | `changing_weight`、`full_after_low_weight` | 2 失败 | 2 通过 |
| `cache_variants` | `one_state_revisits_cached_times_with_new_weights` | 第 48 步失败 | 240 步一致 |
| `cache_variants` | `compare_control`、`live_switch` | 2 通过 | 2 通过 |
| `mask_equivalence` | `mask_membership_matches_parent_walks` | 通过 | 通过 |
| `sync_review` | `sorting_is_applied_when_pose_has_not_changed` | 失败 | 通过 |
| `sync_review` | `child_root_z_tracks_its_parent_slot_on_a_nonzero_band` | 失败 | 通过 |
| `sync_review` | `empty_slot_restores_its_local_transform_on_first_sync` | 失败 | 通过 |

新增 11 个用例中，基线失败 8 个，原型全部通过。遮罩等价性使用固定种子 93，生成 128 组有父先子后顺序的骨骼，每组执行 128 次随机添加、移除或清空。每次对全部骨骼及未知名称查询成员关系，与原来的祖先遍历语义比较。共 16,384 次操作，该测试没有覆盖所有可能的渲染姿势。

**本轮实际验证**　独立原型的 Core 与 Bevy Release 测试共 371 项通过、0 项失败、1 项默认忽略。默认忽略的 [corpus_audit](../../crates/dragonbones-core/tests/corpus_audit.rs) 已另行运行，29 套素材均通过，131 个骨架、185 段动画、22,200 帧，JS 解析对照为 29 / 0 / 0。格式检查和上述两包库及测试的严格 Clippy 通过。该轮不含 demo，也没有执行真实 GPU 渲染。

语料审计验证结构和 IR 快照，并检查运行中的值是否有限。它不对全部 22,200 帧做 JS 逐矩阵比对，也不能证明权重和遮罩策略与 JS 一致。相关方法见[已有语料审计说明](../core_audit.md)。

### 6.4 性能复测

需要比较性能时，分别准备一份干净基线和一份只应用 `prototype.patch` 的候选副本，两边都应用 `benchmarks.patch`。以下命令每次得到一轮样本。

```bash
git apply --no-index "$E/benchmarks.patch"
cargo bench --locked -p dragonbones-core --bench mask_review
SPARSE=1 ST=1 N=240 cargo bench --locked -p dragonbones-bevy --bench sync_review
```

输出依次为场景名、迭代数、分配总次数、累计申请字节、每次迭代纳秒。`SPARSE=1` 启用销毁后的场景，`ST=1` 将 `PostUpdate` 切至单线程。测默认执行器时移除 `ST` 环境变量，代码按变量是否存在判断，`ST=0` 仍会启用单线程。

复现耗时表时，在两个实验副本的基准源文件里都临时去掉 `#[global_allocator]` 注册，保留其余逻辑，使用 `N=360` 跑 Bevy。此时分配列无效。计时应使用各自编译好的可执行文件，避免将 Cargo 编译时间算入。`stats.py` 使用 Linux CPU 亲和性，固定 CPU 6、随机种子 1712，将第 0 轮写入 CSV 但排除在中位数之外。若机器的可用 CPU 集不同，改用同一个可用逻辑核并记录变动。

若使用实验包内的 `stats.py` 复测，将两份可执行文件复制到脚本所在目录。可执行文件路径可从 `cargo bench --locked -p <包名> --bench <基准名> --no-run` 输出的 `Executable` 行获得。原始 CSV 中 `told` 是基线，`tnew` 是最终原型，`tdense` 是全量清空索引数组的中间实现。下面按这套命名运行，生成新的 CSV，保留原始记录。

```bash
cd "$E"
ROUNDS=11 python3 stats.py repeat-core told-core tnew-core
env -u ST SPARSE=1 N=360 ROUNDS=9 python3 stats.py repeat-bevy told-bevy tnew-bevy
```

在评审基线中，可以运行 [Core allocations](../../crates/dragonbones-core/benches/allocations.rs) 和 [Bevy sync](../../crates/dragonbones-bevy/benches/sync.rs) 作为常规回归对照。两者没有完整覆盖本轮新增的局部遮罩与稀疏父子场景。

<a id="delivery"></a>

## 7. 拆分提交与验收

建议把正确性和性能分别提交，便于独立回退。各项不依赖仓库外的临时目录。缓存策略尚未确定时，可以先推进 B1～B3 和工作区复用。

| 建议提交 | 主要修改 | 对应验收 |
|---|---|---|
| 1. Core 缓存适用条件 | `animation/player.rs`、`armature/armature.rs`，配套缓存回归测试 | 第 1 节的 5 组组合、持续变权重、同帧切换、多实例隔离。先将现有 `Vec<String>` 的非空判断封装为内部方法，避免依赖遮罩优化。 |
| 2. Bevy 排序与坐标空间 | `sync.rs` 中的顶层有效变换、父槽继承和网格更新顺序 | B1～B3 首帧通过。开启和关闭跳过优化时，场景输出一致。 |
| 3. Core 遮罩刷新 | `animation_state.rs`、`timeline_states/rebuild.rs` | 随机成员关系对照、目标刷新保留游标、完整重建仍重建约束。分别比较重复添加、单骨切换、整树重建。 |
| 4. Bevy 索引和缓冲复用 | `SyncScratch`、父槽查询、链接解析、干净场景提前退出 | 240 帧静止父子场景不引入额外堆分配。比较密集、稀疏、深层嵌套和普通播放场景，并确认生命周期清理无回退。 |

### 7.1 正式合入前的补充检查

本清单记录工作区实现的验收进度。实测条件及覆盖边界见[第 8 节](#implementation)。

**Core**

- [x] 选择姿势一致性，保留第 1.2 节的 JS 原始观测值，记录[与 JS 的差异 D-6.20](../model_mapping.md)。
- [x] 对齐采样时刻后比较动态曲线的 6 个矩阵分量。覆盖小于一个缓存帧的步长、反向播放、定位、跨循环和淡入淡出，并检查事件顺序与 Z 序。
- [x] 覆盖配置中重复名称、遮罩从空到非空再清空、单状态播放中修改遮罩、不同播放权重交替、换肤与同名外部动画。检查特殊状态没有填充或污染完整姿势表。
- [x] 核对 [缓存复用](../../crates/dragonbones-core/tests/cache.rs)、[重播](../../crates/dragonbones-core/tests/cache_replay.rs)、[换肤](../../crates/dragonbones-core/tests/cache_skin.rs) 和 [动作事件](../../crates/dragonbones-core/tests/golden_events.rs)。确认普通循环动画仍命中缓存，预热后没有出现新的持续分配。

**Bevy**

- [x] 覆盖顶层根自身 Z 非零、运行时修改排序步长、父子两级以上嵌套和父槽显示切换。检查层级偏移只加一次，隐藏状态和父槽选择一致。
- [x] 覆盖 `Empty ↔ Local ↔ ArmatureSpace`、跨图集替换、蒙皮和表面变形。观察切换首帧及后续静止帧，防止局部变换丢失或重复应用。
- [x] 在槽号复用、删除子根、删除父根、场景重新加载后验证 `touched`、`dirty`、`resolved` 无旧值泄漏。验证 [生命周期](../../crates/dragonbones-bevy/tests/lifecycle.rs)、[子骨架](../../crates/dragonbones-bevy/tests/child_armature.rs)、[排序](../../crates/dragonbones-bevy/tests/sorting.rs)、[挂点](../../crates/dragonbones-bevy/tests/bone_attachment.rs) 和 [系统调度](../../crates/dragonbones-bevy/tests/schedule.rs)。
- [x] 对可见性传播、裁剪、透明排序、材质引用计数和动态网格做真实渲染检查。通过离屏 GPU 像素回读验证实际绘制结果。

### 7.2 最终验证与回退

在完成实现的工作区运行项目检查。下列命令包含完整工作区与常规基准，覆盖范围大于第 6 节的原型验证。

```bash
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo bench --locked -p dragonbones-core --bench allocations
cargo bench --locked -p dragonbones-bevy --bench sync
```

验收记录中分别列出提交号、工具链、场景数量、是否推进动画、调度器、预热与采样次数、耗时中位数、分配次数，以及实际通过、跳过、未执行的测试。保留原始计时，避免仅凭一轮或单个素材判断收益。

如果出现兼容性回退，先用相同条件重跑对应最小用例。缓存差异优先检查选表、帧号失效和时间量化，渲染差异优先比较父槽矩阵、子根矩阵及本帧的 `visual.kind`。如索引方案只在稀疏场景退化，可单独回退工作区表示，保留排序与坐标修复。若遮罩优化改变了约束或事件行为，可先恢复原来的目标刷新逻辑，保留独立验证过的缓存策略。

<a id="implementation"></a>

## 8. 工作区实现与复测

### 8.1 已采用的行为

**Core 以姿势正确性为准。** 仅当宿主动画单独播放、权重恰为 1、无遮罩、非叠加、重置到默认姿势且允许控制显示时，才选择完整姿势表。淡入完成后开始复用。其他状态按实际时间求值，帧号重置为 `-1`。单独指定了 `display_controller` 的插槽绕过其矩阵缓存，骨骼和其余插槽仍可复用。第 1.2 节中前四种切换与 DragonBonesJS `64b6c69` 的开缓存结果存在有意差异，Rust 采用该表的“关闭缓存”列。动态曲线仍应在对齐的采样时刻比较。

[局部姿势缓存](../../crates/dragonbones-core/src/armature/frame_cache.rs) 解决了一个额外的重播问题。命中历史帧会跳过骨骼变换轴。若随后只移动父骨，子骨需要用上一次姿势的局部变换重新计算世界矩阵。实现保留公开的 10 个全局变换分量和原偏移，用独立数组记录偏离单位变换的局部分量。首次进入已缓存的动画帧和退出缓存时恢复局部姿势。连续命中继续读取全局矩阵。骨骼透明度和曲面变形轴独立求值。

[运行时遮罩](../../crates/dragonbones-core/src/animation/bone_mask.rs) 按需分配，记录名字的出现次数。标准骨架按父先子后顺序标记子树，手工构造的逆序父索引可回溯祖先。目标刷新复用临时状态数组，保留活动轴的游标和相对顺序。约束轴仍由完整重建负责。

**Bevy 在当帧更新实际绘制顺序。** 顶层排序偏移只进入同步用的根矩阵副本，子骨架继承父槽的世界变换。Bevy 0.20 会保留透明绘制项的排序键，单独写入 `GlobalTransform` 可能使屏幕继续显示旧顺序。[同步系统](../../crates/dragonbones-bevy/src/sync.rs) 在深度改变时将 `Mesh2d` 标记为已变更，并在资源事件、包围盒和可见性处理之前完成写入。显示切换先确定最新网格坐标空间。替换同布局图片会使受影响的绑定失效。曲面内部控制点也参与姿势哈希。

### 8.2 当前版本如何验证

第 7.2 节的检查之外，可以直接运行以下目标。实时 JS 对照需要第 6.2 节的 JS bundle，常规回归测试可独立运行。

```bash
cargo test --locked -p dragonbones-core --test cache_variants --test mask_equivalence
cargo test --locked -p dragonbones-bevy --test child_armature --test multi_atlas --test surface_mesh
cargo test --locked -p dragonbones-bevy --test render_gpu -- --ignored
DB_CORPUS_DIRS="$PWD/assets" DB_CORPUS_PARITY=40 cargo test --locked --release -p dragonbones-core --test corpus_audit -- --ignored
cargo bench --locked -p dragonbones-core --bench advance -- mask/
cargo bench --locked -p dragonbones-bevy --bench sync -- sync/nested
```

[缓存变体测试](../../crates/dragonbones-core/tests/cache_variants.rs) 包括动态曲线、反向定位、跨循环、同帧恢复、淡入淡出、动作事件和 Z 序。[遮罩等价性测试](../../crates/dragonbones-core/tests/mask_equivalence.rs) 保留固定种子的 16,384 次随机操作，并覆盖重复名称和乱序骨骼。[离屏渲染测试](../../crates/dragonbones-bevy/tests/render_gpu.rs) 需要图形设备，检查正常混合模式下的前后遮挡、可见性、视锥裁剪、蒙皮网格切换与变形，以及释放后材质和骨架的数量。

**本次验收**　Linux x86-64，Rust 1.100.1，Bevy 0.20.0，Node.js 26.14.0。以下两套常规测试有重叠，分别列出。

| 检查 | 结果 |
|---|---|
| 工作区格式、严格 Clippy、`git diff --check` | 通过 |
| Core 与 Bevy API 文档 | 生成成功。Core 的 20 条链接警告与基线一致 |
| `cargo test --locked --workspace`，包括 demo 和文档测试 | 391 通过、0 失败、2 默认忽略 |
| Core 和 Bevy 的 Release 测试 | 387 通过、0 失败、2 默认忽略 |
| 单独执行 `corpus_audit` | 29 套素材通过，131 个骨架、185 段动画、22,200 帧。JS 解析一致 29、不一致 0、跳过 0 |
| 单独执行 `render_gpu` | Radeon 680M 的 Vulkan 离屏渲染和像素断言通过 |
| 常规基准 | `allocations`、`advance` 中 9 个遮罩场景、`sync` 中 20 个场景均完成 |

JS 对照在独立副本使用评审实验保存的 Pixi 8.x bundle。第 1.2 节五组重放结果与实验记录逐项相同。语料审计对比解析结构与 IR 并检查推进时数值有限。另在合成骨架上以固定种子执行 100,000 步随机操作，混合播放、淡入淡出、遮罩、权重、定位、反向推进和显示控制。在对齐的采样时刻比较 Rust 开关缓存后的矩阵、透明度、显示索引、事件与绘制顺序，未发现差异。GPU 检查使用离屏目标，未覆盖所有混合模式和窗口显示环境。

### 8.3 同机性能对照

2026-12-18，基线为 `a047417`，候选为本节所述的工作区实现。与第 5 节使用相同工具链、素材和 CPU 6。两版分别编译第 6.4 节的实验基准，随机化运行顺序，排除第 0 轮，计时与分配分开测量。

Core 在预热 24 帧并应用初始遮罩后，每轮执行 200 次单骨切换，每次含两次 1/60 秒推进。下表为 11 轮耗时中位数。整树重建列单独测量清空并重新添加子树，不推进动画。

| 素材 | 单骨基线 μs/次 | 单骨实现 μs/次 | 耗时变化 | 分配次数/次 | 整树重建耗时变化 |
|---|---:|---:|---:|---:|---:|
| Dragon | 10.011 | 4.623 | -53.8% | 20 → 4 | -3.0% |
| PlantAnimate | 14.868 | 6.371 | -57.2% | 22 → 3 | -3.0% |
| Rooster_Ani | 23.761 | 9.262 | -61.0% | 22 → 3 | -32.5% |

**内存取舍。** 在三套素材上开启 24 Hz 缓存并预热，按分配器记录的堆申请量减释放量，Dragon 从 109,517 增至 125,949 字节，PlantAnimate 从 251,925 增至 276,549 字节，Rooster_Ani 从 785,157 增至 867,125 字节。增加约 10%～15%，主要用于局部姿势恢复。可用 `allocations` 基准的 `cache24_live_B` 查看预热净增量。预热后再播放 600 帧，三者均为 0 次分配。该指标不代表进程常驻内存。

Bevy 无窗口计时采用默认调度器，预热 40 次，每轮 360 次，取 9 轮中位数。静止场景只跑 `PostUpdate`，播放场景每次先推进 1/60 秒。分配列为单线程 `PostUpdate` 执行器另测 240 次的总量，取 5 轮中位数。

| 场景 | 基线 μs/次 | 实现 μs/次 | 耗时变化 | 分配次数/240 次 |
|---|---:|---:|---:|---:|
| 100 组静止父子骨架 | 42.932 | 30.263 | -29.5% | 1,920 → 0 |
| 1,024 组销毁至 1 组 | 11.328 | 10.979 | -3.1% | 720 → 0 |
| 100 个静止 Dragon | 76.767 | 68.288 | -11.0% | 0 → 0 |
| 100 个静止 Dragon，强制全量同步 | 284.197 | 180.992 | -36.3% | 0 → 0 |
| 100 个播放中的 Dragon | 399.245 | 330.279 | -17.3% | 608 → 608 |
| 50 个播放中的 Rooster_Ani | 474.416 | 436.701 | -7.9% | 209 → 209 |

另以仓库的 `sync/nested` 基准测量 10 条各含 16 层的静止骨架链。两版使用相同的合成素材和默认调度器，固定 CPU 6，预热 3 秒，采集 100 个样本。每次 `PostUpdate` 的耗时中位数从 39.119 μs 降至 28.561 μs，下降 27.0%。

以上数字描述特定工作负载的 CPU 耗时。实际帧率还受 GPU、其他系统和场景构成影响。
