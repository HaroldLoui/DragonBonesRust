# Bevy 适配层公开 API 评审与实施记录

**实施状态**　已落地 P0、P1 和 P2 的游戏验证。可直接运行 `cargo run --release -p dragonbones-game`。已有调用请先看[迁移表](#migration)，新项目从[适配层示例](../../crates/dragonbones-bevy/README.md)或 [Signal Yard](../../crates/dragonbones-game/README.md) 开始。

**阅读说明**　[实施结果与限制](#implementation)记录当前行为。第 1–11 节保留 2026-12-20 的原始评审和建议，基线为 `fbc0e9037aa1b25183ee6544aabec49dde681835`。其中“当前”“已有”和行号均指这一历史版本。源码链接指向工作区的相应文件，部分实现已拆分到新模块。

**基线结论**　现有接口足以搭建简单的 2D 游戏原型。游戏接入最容易出错的四件事是播放次数、装配结果、事件归属和当前状态。建议先解决这四项，再用可玩关卡验证混合、挂点、命中和缓存接口。性能基线见[第二轮修复复测](core_bevy_followup_review.md#implementation)。

## 1. 交付顺序

| 优先级 | 游戏代码需要回答的问题 | 交付内容 |
|---|---|---|
| P0 | [动作会播放几次？](#play-count) | 统一播放次数，修正 Demo，增加显式播放方法 |
| P0 | [角色何时可用，失败后如何恢复？](#loading) | 装配状态、就绪与失败消息、命令时序 |
| P0 | [谁触发了这次攻击，来自哪次播放？](#events) | 实体、根实体、动画名与状态身份 |
| P0 | [角色正在播放什么，能否切换动作？](#status) | ECS 只读状态、进度与完成查询 |
| P1 | [行走时怎么让上半身攻击？](#mixing) | 分层、权重、遮罩与定向控制 |
| P1 | [手部、武器和插槽在哪里？](#spatial) | 骨骼与插槽查询、空间转换、挂点时序 |
| P1 | [鼠标或攻击线段命中了什么？](#hit-test) | 世界坐标下的包围盒查询 |
| P1 | [如何配置缓存，换图会影响谁？](#assets) | 缓存配置、实际生效值和共享范围 |
| P1 | [怎样只依赖适配层处理常见操作？](#public-surface) | 结构化错误、常用导出、示例与兼容迁移 |
| P2 | [哪些功能等游戏验证后再抽象？](#later) | 高级状态机、调试与编辑器、底层接口收敛 |

**当前已有的能力**包括 JSON 骨架和多页图集加载、根实体与子骨架装配、播放控制、淡入淡出、定位、事件转发、颜色与显隐、显示替换、跨数据换肤、骨骼挂点和销毁回收。入口见[公开导出](../../crates/dragonbones-bevy/src/lib.rs)（基线 L32）和[适配层使用说明](../../crates/dragonbones-bevy/README.md)。Core 另有二进制解析能力，当前 [Bevy 加载器](../../crates/dragonbones-bevy/src/asset.rs)（基线 L46）注册的是 JSON。

<a id="play-count"></a>

## 2. P0 · 播放次数与暂停语义

[播放配置和命令注释](../../crates/dragonbones-bevy/src/player.rs)（基线 L39）将 `-1` 描述为无限循环。实际有两条不同路径。

- 新建状态时，`play` 和 `DragonBonesPlayConfig::new` 默认传 `-1`。[Core 播放配置](../../crates/dragonbones-core/src/animation/player.rs)（基线 L816）对有帧动画把负数替换为素材的播放次数。素材省略 `playTimes` 时，[JSON 解析器](../../crates/dragonbones-core/src/parser/object_data_parser.rs)（基线 L1529）默认取 1。零帧动画单独处理为一次。
- 运行中调用 [`set_loop`](../../crates/dragonbones-bevy/src/player.rs)（基线 L573） 会直接改写所有活动状态的 `play_times`，没有经过上述归一化。时间轴的[末帧插值条件](../../crates/dragonbones-core/src/animation/timeline_state.rs)（基线 L210）还会明确判断次数是否为 0，不能把负数和 0 混用。

[Demo 的循环切换](../../crates/dragonbones-demo/src/main.rs)（基线 L1347）和[动画选择](../../crates/dragonbones-demo/src/main.rs)（基线 L1548）都用 `-1` 表示 Loop。Dragon 的 `walk` 已配置为循环，容易掩盖问题。可用 [BalloonZombie 的 Death](../../assets/BalloonZombie/BalloonZombie_ske.json) 验证省略次数的情况。

**建议约定**

| 输入 | 期望语义 | 建议入口 |
|---|---|---|
| `-1` | 使用所选动画的素材默认次数 | 保留 `play` 和配置构造器的现有默认行为 |
| `0` | 无限循环 | `play_loop(entity, name)` |
| `1` | 播放一次 | `play_once(entity, name)` |
| `N > 1` | 播放 N 次 | 现有 `play_times(entity, name, n)` |

另建议提供 `play_default(entity)` 选择默认动画。默认动画与默认播放次数是两个独立选项。运行中恢复素材次数时，按每个状态的动画来源解析。保留旧整数接口，记录其他负数的兼容策略。

**现在就能用的写法**　已有实例可显式指定次数。以下示例中的 `commands` 是 `MessageWriter<DragonBonesCommand>`。仅在进入对应状态时发送一次。

```rust
if entered_jump {
    commands.write(DragonBonesCommand::play_times(entity, "jump", 1));
} else if entered_walk {
    commands.write(DragonBonesCommand::play_times(entity, "walk", 0));
}
```

**验收**　使用默认循环、默认单次和零帧素材，对照启动、运行中改次数、末帧插值、`loopComplete` 与 `complete`。保持[暂停和调速](../../crates/dragonbones-bevy/src/player.rs)（基线 L532）的现有语义。暂停将状态时间倍率设为零，淡入淡出和子时钟仍可能推进。暂停期间切换动画、定位或改速后，恢复时应使用记住的速度。

<a id="loading"></a>

## 3. P0 · 加载、装配与命令时序

[装配请求](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L269）是一次性的。已有 `WaitingForAssets`、`Ready`、`Failed` 三个阶段，实例生成后修改请求字段不会重建。

| 当前行为与风险 | 建议处理 |
|---|---|
| [装配系统](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L871）在资产集合中查不到骨架或图集就等待。文件缺失和解析失败也可能一直停在等待中 | 对资产服务器管理的句柄区分加载中与确定失败。保留手动注入资产、替换等待中句柄的用法 |
| 图集数据可用时，依赖的 PNG 可能仍在加载或已经失败 | 明确 `Ready` 表示实例可接收命令，另行暴露贴图依赖状态。缺失贴图须能定位到图集页 |
| [初始播放](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L1035）忽略 `play()` 返回值，显式写错动画名仍可能进入 `Ready` | 显式指定无效动画时报告失败并清理已获取的资源。`animation: None` 且素材无默认动画时允许静态展示 |
| [命令系统](../../crates/dragonbones-bevy/src/player.rs)（基线 L674）在找不到实例时直接报告错误 | 区分尚未就绪、装配失败、实体已销毁和普通无关实体。首版继续及时报错，避免旧命令在重建后意外执行 |

建议增加 `DragonBonesReadyEvent` 和 `DragonBonesLoadFailedEvent`，通过 Bevy 消息携带请求实体及装配结果。组件保留最新状态，消息只在状态转换时发送一次。同一失败请求避免逐帧重复装配或刷屏，换句柄、明确重试或资产恢复后允许重新装配。

**验收**　覆盖缺失文件、损坏 JSON、缺页、PNG 失败、未知骨架、未知初始动作、静态骨架、异步就绪前发命令、等待中销毁及失败后重试。失败路径不可残留时钟成员、骨架绑定、网格、材质或数据注册。扩展[装配状态测试](../../crates/dragonbones-bevy/tests/armature_state.rs)与[生命周期测试](../../crates/dragonbones-bevy/tests/lifecycle.rs)。

<a id="events"></a>

## 4. P0 · 动画事件必须能定位到角色和播放状态

当前 [`DragonBonesEvent`](../../crates/dragonbones-bevy/src/events.rs)（基线 L36） 携带 `ArmatureIdx` 和 Core 的 [`EventObject`](../../crates/dragonbones-core/src/event/event_object.rs)（基线 L25）。事件可包含时间、事件名、骨名和槽名。事件名不能可靠标识动画片段，Core 事件也未保留发出事件的动画状态。多个敌人并发攻击时，游戏需要自行反查实体。混合播放、子骨架事件和索引复用会进一步增加歧义。

**建议保留现有字段，并提供以下信息。** 字段名为提案，可用新消息类型兼容已有消费者。

| 信息 | 语义 |
|---|---|
| `entity` | 实际发出事件的骨架实体，可以是子骨架 |
| `root_entity` | 最外层骨架实体，便于定位角色。顶层事件两者相同 |
| `animation` | 事件产生时的动画片段名。没有动画来源时允许为空 |
| `state_id` | 区分同一动画连续播放或同名多层状态的身份，限定在所属骨架实例内 |

在 Core 创建事件时记录动画名和状态身份，在适配层绑定有效时记录完整 Bevy 实体身份。不得在消费时用“当前动画”或已复用的 `ArmatureIdx` 猜测旧事件来源。状态身份可参考 [Core 的带代次状态索引](../../crates/dragonbones-core/src/animation/state_id.rs)（基线 L4）。事件已排队但实体已销毁时，保留旧身份并允许消费方安全跳过。

**验收**　两个角色同帧发出同名攻击事件、子骨架发出音效、同名动画在不同层交叠、旧动作结束同帧切换新动作、销毁后复用索引。核对归属、顺序、次数和原始负载。扩展 [Bevy 事件测试](../../crates/dragonbones-bevy/tests/events.rs)、[子骨架测试](../../crates/dragonbones-bevy/tests/child_armature.rs)与 [Core 派发测试](../../crates/dragonbones-core/tests/event_dispatch.rs)。

<a id="status"></a>

## 5. P0 · 只读播放状态

[`DragonBonesPlaybackState`](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L90） 只记住期望速度和暂停标记。当前 [Demo 进度条](../../crates/dragonbones-demo/src/main.rs)（基线 L1816）通过 `NonSend<DragonBonesRuntime>` 读取 Core 的 `states().next()`，而[定位命令](../../crates/dragonbones-bevy/src/player.rs)（基线 L448）从 `last_state()` 开始选择。交叉淡入淡出时，两者可能指向不同状态。

建议在每个已装配的骨架实体上提供只读 `DragonBonesAnimationStatus`，供普通 ECS 查询使用。

- 主状态按最近一次启动且仍有效的状态选择，与默认定位目标保持一致。需要多层信息时支持按状态身份、层或组查询，明确同名匹配规则。
- 暴露动画名、状态身份、当前时间、单轮时长、归一化进度、当前轮次、配置次数、暂停、停止、完成和淡入淡出状态。提供 `is_playing(name)`、`progress()`、`is_completed()` 等便捷查询。
- 明确无活动状态、零时长、单次结束、无限循环回绕和暂停的返回值。区分期望速度与实际推进速度，避免把暂停判为完成。
- 在 `Update` 的 `DragonBonesSystems::Advance` 结束前刷新。静止时避免重复标记组件变更，播放时避免逐帧复制动画名或分配状态列表。子骨架同步各自的状态。

**验收**　进度条和角色控制系统只通过 ECS 读取状态。覆盖播放、定位、暂停、恢复、变速、停止、完成、混合、重播与回收重建。重点检查结束事件仍能识别旧状态，即使快照已指向新状态。

<a id="mixing"></a>

## 6. P1 · 分层混合、遮罩与定向控制

[适配层配置](../../crates/dragonbones-bevy/src/player.rs)（基线 L39）只包含动画名、次数、淡入时长、速度和起始位置。[现有层、组和淡出命令](../../crates/dragonbones-bevy/src/player.rs)（基线 L582）作用于所有活动状态，`fade_in` 使用第 0 层和默认组。游戏无法直接在创建攻击状态时限定上半身，同时保留行走状态。

建议从 [Core 的 AnimationConfig](../../crates/dragonbones-core/src/model/animation_config.rs)（基线 L10） 逐项引入配置，沿用已有默认值。新增定向操作，保留原命令的全体作用范围。

| 配置 | 要解决的问题 |
|---|---|
| `layer`、`group`、`fade_out_mode` | 创建时就决定混合顺序和需要淡出的旧状态 |
| `weight`、`additive` | 调整贡献权重和叠加方式，逐项验证 Core 的实际混合行为 |
| `bone_mask` | 按骨名添加、移除、清空遮罩，可选择是否包含后代 |
| `reset_to_pose`、`display_control` | 控制未驱动骨骼的默认姿势及插槽显示权 |

定向播放控制应能指定状态身份，按层或组批量淡出时不影响其他层。检查同名多层定位、按层调速、暂停恢复后的速度继承，以及失效目标的错误反馈。

**验收**　用有上下身骨骼的测试素材验证下半身循环行走、上半身单次攻击和攻击结束后的恢复。检查遮罩增删、权重变化与换装发生在同一缓存帧时的姿势。复用[遮罩等价测试](../../crates/dragonbones-core/tests/mask_equivalence.rs)和[缓存变体测试](../../crates/dragonbones-core/tests/cache_variants.rs)。

<a id="spatial"></a>

## 7. P1 · 骨骼、插槽和空间转换

已有 [`bone_transform`](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L220） 返回骨架空间的仿射变换，调用方要自己组合根变换。已有 [`DragonBonesBoneAttachment`](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L135） 可以跟随骨骼。公开的 `DragonBonesInstance.slots` 保留装配时的绘制顺序，不能把列表下标当作稳定的 `SlotIdx`。

建议提供以实体为入口的查询，具体可由 Bevy 系统参数聚合实体、变换和运行时数据。

- `bone_world_transform`、`slot_world_transform`、`slot_entity` 支持按名查询，返回完整仿射变换以保留斜切。明确槽的逻辑变换与蒙皮渲染实体变换的区别。
- `world_to_armature`、`armature_to_world` 处理根节点翻转、负缩放、旋转、斜切和嵌套子根。明确逻辑坐标是否包含排序用 Z 偏移。不可逆变换返回可处理的错误。
- [挂点同步](../../crates/dragonbones-bevy/src/sync.rs)（基线 L449）安排在 `SyncTransforms` 之后。建议提供公开的挂点同步结束顺序标记，避免生成子弹时读取上一帧位置。定义骨名不存在及目标销毁后挂点的行为。

**验收**　武器和特效跟随同一只手，世界坐标往返在容差内。交换槽顺序、切换普通与蒙皮显示、移动父根后可在同帧查到正确实体和变换。扩展[挂点测试](../../crates/dragonbones-bevy/tests/bone_attachment.rs)与[调度测试](../../crates/dragonbones-bevy/tests/schedule.rs)。

<a id="hit-test"></a>

## 8. P1 · 点选和线段命中

Core 已有 [骨架包围盒查询](../../crates/dragonbones-core/src/armature/armature.rs)（基线 L931）和[插槽级查询](../../crates/dragonbones-core/src/armature/slot.rs)（基线 L1651）。它们可能更新槽矩阵，调用时需要可变访问。骨架点选只返回布尔值，骨架线段接口只返回交点，不能直接提供完整的命中槽信息。

建议封装 `contains_point(entity, world_point)` 和 `intersects_segment(entity, start, end)`。先将世界坐标转换到骨架空间，再将结果转回世界空间。需要命中详情时返回槽实体、交点和可用的法线。明确多个包围盒重叠时的选择顺序、隐藏槽策略及线段完全位于包围盒内的语义。没有自定义包围盒时返回未命中，保留与实体无效、变换不可逆的区别。

**验收**　覆盖矩形、椭圆、多边形、边界点、零长度线段、翻转和非均匀缩放。与 [Core 几何测试](../../crates/dragonbones-core/tests/bounding_box.rs)交叉核对。游戏层无需直接借用工厂来更新槽矩阵。

<a id="assets"></a>

## 9. P1 · 缓存配置和换装范围

**动画缓存。** 当前需要调用 [BaseFactory::set_armature_cache_frame_rate](../../crates/dragonbones-core/src/factory/base_factory.rs)（基线 L1135）。建议通过装配配置或命令请求缓存帧率，同时查询实际生效帧率和当前是否使用缓存。Core [正帧率初始化后不会直接改写](../../crates/dragonbones-core/src/armature/armature.rs)（基线 L290），子骨架和后续同类实例还有继承规则。接口应明确报告实际值，避免承诺任意动态改频或关闭。帧缓存、图片网格共享和静止同步跳过是三项独立设置。

**换装与共享。** 已有 `replace_skin`、`replace_skin_from`、`replace_display`、`clear_display` 和 `replace_atlas`。其中 [`replace_atlas`](../../crates/dragonbones-bevy/src/player.rs)（基线 L771） 虽然接收实体，实际会刷新使用同一主图集注册键的多个实例。文档和示例应写清影响范围，并说明子骨架显示替换的限制。单角色外观变化优先使用换肤或替换显示。

**验收**　覆盖缓存首次配置、重复配置、父子继承、混合期间回退、两个实例共享图集时换页、跨来源换肤再切回、失败回滚和销毁后资源归零。参照[多页测试](../../crates/dragonbones-bevy/tests/multi_atlas.rs)与[跨数据换肤测试](../../crates/dragonbones-bevy/src/runtime_cross_data_tests.rs)。

<a id="public-surface"></a>

## 10. P1 · 错误、导出与兼容迁移

1. [`DragonBonesCommandError`](../../crates/dragonbones-bevy/src/player.rs)（基线 L431） 只有目标实体和文本。建议增加 `DragonBonesCommandErrorKind`，至少区分实例未就绪、目标失效、动画或槽不存在、皮肤不可用、图集缺页和参数无效。保留可读文本。P0 先覆盖装配与命令时序错误，P1 补齐其余分支。业务代码应能按类别恢复，无需解析字符串。
2. 补齐 [prelude](../../crates/dragonbones-bevy/src/lib.rs)（基线 L50） 中的装配状态、播放状态、命令错误和系统顺序类型。说明哪些类型仍需从 crate 根导入。为高级调用者提供公开的加载错误类型和底层访问说明。
3. [`DragonBonesRuntime.factory`](../../crates/dragonbones-bevy/src/runtime.rs)（基线 L32） 公开可写，直接装卸 Core 实例可能绕过 Bevy 的实体绑定、材质与网格回收。优先补足只读查询和命令，保留高级访问入口。日常游戏系统逐步移除对 `NonSend<DragonBonesRuntime>` 和 Core 类型的直接依赖。
4. 公开结构体增加字段会影响字面量构造，枚举新增变体会影响穷尽匹配。优先采用新增组件、独立消息或构造器。确需破坏兼容时，列出旧写法、新写法与迁移版本，避免静默改变现有命令范围。
5. 同步更新根 README、适配层 README、Rustdoc 和 Demo。根 README 的待办仍列出已支持的定位、换装等能力，需与实现核对。增加一个只直接依赖 `bevy` 和 `dragonbones-bevy` 的示例，覆盖装配、播放、查询、事件响应、换装、错误处理与销毁。

<a id="later"></a>

## 11. P2 · 游戏验证后的扩展

- **高级动画状态机**　先在游戏层验证待机、移动、跳跃、攻击、受击和死亡之间的转换。多个角色确有重复需求时，再提取转换条件、优先级和打断规则。
- **调试与编辑器**　从 Demo 提取可选的骨骼、插槽、包围盒 Gizmos 和播放状态检查工具。编辑器接入保持可选，默认运行时无需加载调试 UI。
- **底层接口收敛**　盘点仍需要直接访问工厂的操作，补齐受控入口和迁移示例后，再决定是否收紧字段可见性。

<a id="implementation"></a>

## 12. 实施结果与限制

- [x] **P0**　播放次数、装配与贴图状态、事件来源、读状态和主动画定位已统一。预览器用 ECS 快照驱动进度条，支持切换素材、暂停和调速。
- [x] **P1**　适配层提供分层混合、定向命令、空间查询、命中、换装、缓存和结构化错误。游戏的[依赖清单](../../crates/dragonbones-game/Cargo.toml)只有两个直接依赖，普通游戏系统通过两套 prelude 使用 API。
- [x] **P2 验证**　关卡覆盖待机、移动、跳跃、下落、射击、受击、死亡、胜利与重开。已提取可选 Gizmos，保留游戏内的优先级决策。尚无第二套独立的角色转换规则可以证明通用状态机的接口合适，暂不引入编辑器或统一状态机依赖。

### 12.1 按帧接入

| 调度位置 | 实际接口和语义 | 验证入口 |
|---|---|---|
| `Update` 的 `Cleanup` 前 | 销毁旧请求实体。清理系统释放父子绑定、网格、材质和数据注册 | [生命周期](../../crates/dragonbones-bevy/tests/lifecycle.rs)、[重开关卡](../../crates/dragonbones-game/src/tests.rs) |
| `Setup` 后、`Advance` 前 | `DragonBonesReadyEvent` 表示请求实体可以接收命令。`DragonBonesRetry` 重试失败请求或图片。成功后修改请求字段不重建 | [加载与恢复](../../crates/dragonbones-bevy/tests/armature_state.rs) |
| `Advance` 后 | `DragonBonesAnimationStatus`、`DragonBonesTextureStatus` 与事件、错误在同一更新内可读。PNG 失败通过 `Texture { page, image }` 报告，骨架仍可控制 | [公开 API](../../crates/dragonbones-bevy/tests/public_api.rs)、[事件](../../crates/dragonbones-core/tests/event_dispatch.rs) |
| `PostUpdate` 的 `SyncTransforms` 后 | `DragonBonesQuery` 查询逻辑骨骼、插槽、渲染矩阵、坐标转换、点和线段 | [空间查询](../../crates/dragonbones-bevy/tests/spatial.rs)、[调度](../../crates/dragonbones-bevy/tests/schedule.rs) |
| `SyncAttachments` 后 | 读取武器挂点变换和 `Attached` / `MissingRoot` / `MissingBone`。此时发出的命令会在下一次 `Advance` 处理 | [关卡开火逻辑](../../crates/dragonbones-game/src/level.rs)、[挂点](../../crates/dragonbones-bevy/tests/bone_attachment.rs) |

各集合都属于 `DragonBonesSystems`。`Setup` 的成功消息面向请求根实体。嵌套子骨架分别持有自己的播放状态、贴图状态和事件身份。未就绪命令返回 `NotReady`，装配失败返回 `BuildFailed`。无关实体、已销毁实体和不匹配的绑定分别报告 `NotArmature`、`EntityNotFound` 与 `StaleInstance`。失败命令不排队。

### 12.2 播放、事件与缓存

- `play`、`play_config`、`play_times` 和 `set_loop` 对负数都按每个状态保留的素材定义取默认次数。省略次数取 1，参数 `0` 为无限循环，零帧片段固定播放一次。`set_loop` 不会重启动作。预览器切换 Loop / Once 时重新启动同名片段，未结束则保留当前轮内位置。
- [状态快照](../../crates/dragonbones-bevy/src/status.rs)的 `current()` 与默认 `seek` 都选择最近启动、仍在场的顶层状态。`states()` 保持混合顺序。`state(id)`、`in_layer` 和 `in_group` 可区分同名播放。无活动状态时进度为 0、完成为假。零时长状态完成后进度为 1。`is_playing(name)` 检查所有同名状态中是否有播放头在推进。暂停清零实际速度并保留期望速度，包括初始片段的素材速度与定向调速，淡入淡出仍可继续。
- [Core 事件](../../crates/dragonbones-core/src/event/event_object.rs)创建时保存片段名和带代次的状态索引。[Bevy 代理](../../crates/dragonbones-bevy/src/events.rs)在派发时记录发出实体、角色根实体和实例装配代次。旧消息即使在当前快照中已找不到相应状态，也仍携带原始归属。
- [命令](../../crates/dragonbones-bevy/src/player.rs)可在创建时设置层、组、权重、淡出范围、递归骨骼遮罩、姿势重置与显示控制权。`DragonBonesTarget` 按播放身份、层或组选择目标，支持定位、调速、淡出、权重与遮罩控制。`additive` 与参考实现保持一致，保存标记并绕过姿势缓存。当前 Core 没有单独的加法变换计算。
- `set_cache_frame_rate` 接受首次正帧率。重复相同值可用，已有正值后请求改频或关闭会返回 `CacheRateLocked`。当前子骨架递归设置，后续同数据名和骨架名的实例继承工厂记录。`cache_frame_rate()` 返回实际值，`uses_cache()` 表示本帧参与采样，也包括首次填充。不同权重、遮罩或多层混合可能临时绕过缓存。循环衔接与末轮定格、水平翻转和垂直翻转按需切换索引表。一个片段最多保留八种实际用过的组合。姿势记录共用存储。见[缓存变体测试](../../crates/dragonbones-core/tests/cache_variants.rs)。

### 12.3 空间、外观和调试

逻辑插槽矩阵包含骨骼变换及根实体已有的深度，额外排序偏移只出现在渲染矩阵。蒙皮顶点已在骨架空间，因此枪口等逻辑位置应使用 `bone_world_transform` 或 `slot_world_transform`。`slot_entity` 按稳定槽身份解析。根的投影变换不可逆时，逆变换与命中查询返回 `NonInvertible`。

`contains_point` 返回布尔值，`hit_point` 返回最前面的命中槽。`intersects_segment` 选择最近交点，同距离时优先前景槽。线段起点在包围盒内或边界上时返回比例 0 和空法线，零长度线段退化为点选。隐藏骨骼、逻辑槽和根不参与，无自定义包围盒时正常未命中。子骨架用自己的实体查询。多边形按真实顶点计算闭合边界与法线，避免参考实现对偏离原点的多边形和竖直线段产生误判。Core 对有效数据保留 JS 兼容路径。

`DragonBonesSlotInfo::display_name(index)` 查询素材中的显示，`current_display_name()` 返回覆盖后的显示名称。单角色外观使用 `replace_skin`、`replace_skin_from`、`replace_display` 或 `clear_display`。整套换肤会清除所替换槽的旧显示覆盖。运行时替换或创建子骨架显示会报告错误。共享图集的键由骨架与有序去重的图集句柄确定。`replace_atlas` 会影响同一注册下的现有实例、子骨架、导入该来源的皮肤及注册存续期间后建的实例。换页前检查所有已引用纹理，含未选中的显示帧。验证见[多页图集](../../crates/dragonbones-bevy/tests/multi_atlas.rs)和[跨数据换肤](../../crates/dragonbones-bevy/src/runtime_cross_data_tests.rs)。

`DragonBonesDebugPlugin` 独立注册，通过 `DragonBonesDebugConfig` 开关骨骼、插槽和包围盒。预览器与 Signal Yard 都使用 `F1` 切换。底层 `factory` 仍供高级调用者使用。适配层管理的实例应通过命令和 ECS 生命周期装卸，直接操作工厂会绕过绑定和资产回收。

<a id="migration"></a>

## 13. 兼容迁移

**适用范围**　从 `fbc0e90` 升级到本轮工作区代码。两个运行时 crate 在清单中仍为 `0.1.0`，本次没有发版。下列源码不兼容项应随下一次破坏性版本升级发布，按当前版本号建议为 `0.2.0`。

| 原调用 | 迁移方式 |
|---|---|
| 将 `-1` 当作无限循环 | 改为 `play_loop(entity, name)` 或 `set_loop(entity, 0)`。旧的 `play(entity, name)` 继续使用素材次数 |
| 手写完整的五字段 `DragonBonesPlayConfig { ... }` | 使用 `DragonBonesPlayConfig::new("walk").with_play_times(0)`。保留字面量时加 `..DragonBonesPlayConfig::new("walk")` 为新增字段填入默认值 |
| 构造或穷尽解构 `DragonBonesEvent`、`DragonBonesCommandError` | 原有字段仍在。优先用 `MessageReader` 读取，解构时加 `..`。手工构造时需补齐事件的 `entity`、`root_entity`、`animation`、`state_id` 或错误的 `kind` |
| 手写 Core `EventObject` | 补齐 `animation_name`、`state_id`，没有播放来源时可用 `..EventObject::default()` |
| 穷尽匹配 `DragonBonesAction` 或 `DragonBonesSystems` | 增加 `Control` 与 `SetCacheFrameRate` 分支，以及 `SyncAttachments` 分支。错误分类支持后续扩展，应保留兜底分支 |
| 在 `states().next()` 取读数，或用最后一次动画名反查事件 | 读取 `DragonBonesAnimationStatus::current()`。事件用 `entity` 和 `state_id` 区分同名播放，按 `root_entity` 找到游戏角色 |
| 用 `DragonBonesInstance.slots[i]` 代替 `SlotIdx` | 按名称调用 `DragonBonesQuery::slot_entity`。该向量仍为装配时的绘制顺序 |
| 每帧轮询工厂或在生成实体的同时无条件播放 | 通过 `DragonBonesReadyEvent` 启动控制，错误按 `kind` 处理。`animation: Some(...)` 拼错会使装配失败，`None` 可加载静态骨架 |
| 换装时依赖缺失的纹理被清空 | 为选中皮肤和回退显示提供完整图集。缺失纹理、无匹配槽和不支持的子骨架替换会保留原显示并报告错误 |

`DragonBonesArmature` 原有字面量仍可用。新的 `new(skeleton, atlas, name).with_animation(clip)` 适合构造请求。常用类型从 `dragonbones_bevy::prelude::*` 导入。`SkeletonAssetLoader`、`AtlasAssetLoader`、`matrix_to_affine3a` 和 `slot_z` 保留在 crate 根。`DragonBonesRuntime.factory` 保留高级入口，游戏示例无需直接依赖 Core。

## 14. 复核方法

2026-12-22 复测通过。工作区 Debug 和 Release 各通过 449 项，均包含 9 项文档测试。默认跳过的 4 项另行执行，包含 3 项 Vulkan 离屏验证和 1 项 JS 语料审计。离屏设备为 AMD Radeon 680M。

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --release --locked --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps --workspace
# 需要图形设备
cargo test --release --locked -p dragonbones-bevy --test render_gpu -- --ignored
cargo test --release --locked -p dragonbones-demo -- --ignored
cargo test --release --locked -p dragonbones-game -- --ignored
```

在具备 Vulkan 的环境下，适配层测试验证像素、排序和回收，预览器测试依次装配 29 套素材并检查进度条与压测副本，游戏测试渲染初始状态、开火和调试层。[游戏测试](../../crates/dragonbones-game/src/tests.rs)还会用固定时间步自动换装、跳跃、命中三个目标并重开。设置 `DB_SCREENSHOTS` 为已存在的目录可保存离屏图像。

Core 的 [replay](../../crates/dragonbones-core/benches/replay.rs) 记录 427 段动画各 120 帧，普通播放与 24 Hz 缓存播放分别与上一轮基线逐字节一致。另用 [corpus_audit](../../crates/dragonbones-core/tests/corpus_audit.rs) 对照 29 套仓库素材和一套游戏素材的 JS 解析结果，30 套均一致。每套首骨架的动画各推进 240 帧，合计 192 段、46,080 帧。解析对拍与运行时回放是两项独立检查。

### 14.1 回放与分配

在仓库根目录执行下列命令。只有 JS 审计需要 Node 和已初始化的 `DragonBonesJS` 子模块。两个回放文件合计约 790 MiB，保存在 `target/`。

```sh
DB_CORPUS_DIRS="$PWD/assets;$PWD/crates/dragonbones-game/assets" DB_CORPUS_FRAMES=240 \
  cargo test --release --locked -p dragonbones-core --test corpus_audit -- --ignored --nocapture
cargo bench --locked -p dragonbones-core --bench allocations
DB_REPLAY_DUMP="$PWD/target/replay-normal.dat" cargo bench --locked -p dragonbones-core --bench replay
DB_REPLAY_MODE=cached DB_REPLAY_DUMP="$PWD/target/replay-cache.dat" cargo bench --locked -p dragonbones-core --bench replay
sha256sum target/replay-{normal,cache}.dat
```

本轮使用 Rust 1.100.1，在 Linux x86-64 上逐字节比较两种模式各自的历史结果。当前工作区未检出 JS 子模块，审计使用同一份 Core 源码的隔离副本与本地已有的参考运行时。回放的矩阵、绘制顺序、颜色、形变和缓存索引由 `replay` 记录。事件次数和归属由独立测试检查。

| 模式 | 本机回放文件 SHA-256 |
|---|---|
| 普通 | `17b8f6ed935858448a354a43e6d3dc7c13958643710ad7198966281c9f7ae0fc` |
| 24 Hz 姿势缓存 | `4d218b6021c8eba4d73a806040d1cb012d613f3e400a3f435fc2e9728f195782` |

`allocations` 中 Dragon、PlantAnimate 和 Rooster_Ani 的普通推进、24 Hz 缓存和嵌套时钟在预热后各 600 帧均记录到 0 次堆分配。这个数字只涵盖该基准中的 Core 工作负载。Bevy 的[状态快照测试](../../crates/dragonbones-bevy/tests/public_api.rs)另行验证持续播放时状态列表与名称缓冲区复用，以及暂停后没有新的 `Changed<DragonBonesAnimationStatus>`。
