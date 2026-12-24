# DragonBonesRust

[![CI](https://github.com/HaroldLoui/DragonBonesRust/actions/workflows/ci.yml/badge.svg)](https://github.com/HaroldLoui/DragonBonesRust/actions/workflows/ci.yml)

用 Rust 重写 [DragonBones](https://github.com/DragonBones/DragonBonesJS) 运行时核心，并提供 Bevy 2D 适配层。

Core 使用 `f64`、arena 和带代次的状态索引，按官方 TS 运行时对照变换、约束、混合与事件。Bevy 0.20 游戏可以直接通过 ECS 组件、消息和查询接入。

![DragonBonesRust demo](docs/images/dragonbones-demo.png)

## 当前状态

| 部分 | 状态 |
|---|---|
| `dragonbones-core` | 阶段 0–6 已完成：geom/model/parser/runtime/animation/constraints/cache，JSON 与 dbbin 两条数据路径，JS 黄金数据差分 |
| [`dragonbones-bevy`](crates/dragonbones-bevy/README.md) | 装配与错误恢复、播放与混合、ECS 播放状态、事件、世界空间查询、挂点、命中、换装、缓存和渲染 |
| `dragonbones-demo` | 预览器。扫描素材目录，按选择加载骨架，提供进度条与调试视图 |
| [`dragonbones-game`](crates/dragonbones-game/README.md) | Signal Yard 可玩示例。只直接依赖 Bevy 和适配层 |

已验证素材：

- Dragon / Dragon_Blend
- PlantAnimate
- Rooster_Ani
- Surface_P1_4
- 龙（中文文件名）
- PvZ2 Gardendless（`.Art` 上游，21 个 rig）：Peashooter / Sunflower / Wallnut /
  GatlingPea / Torchwood / BasicZombie / Gargantuar / CrazyDave / ZombossHead /
  Shovel / DinoRaptor / AquaVine / ElectricPea / Chomper / Repeater / Cactus /
  Marigold / MelonPult / BalloonZombie / DarkKingZombie / GloomShroom

> 素材来源、`pvzge_web` 仓库删除后的替代渠道、以及如何再导入更多 rig，见
> [docs/assets.md](docs/assets.md)。

> 本地工具链由 [`rust-toolchain.toml`](rust-toolchain.toml) 固定为 **Rust 1.100.1**，适配层使用 **Bevy 0.20.0**。
>
> `DragonBonesJS/` 是 git submodule，固定在上游 commit `64b6c69`。只跑
> `cargo build/test` 不需要它；重新生成黄金数据或对照 TS 源码时需要初始化子模块。

## 快速开始

```powershell
# 新克隆：连同参考运行时一起拉取
git clone --recurse-submodules https://github.com/HaroldLoui/DragonBonesRust.git

# 已有克隆：初始化子模块
git submodule update --init --recursive

# 运行全部测试（core 的黄金数据 + Bevy 适配层测试）
cargo test --workspace

# 列出 demo 自动扫描到的 rig（按加载顺序）
cargo run -p dragonbones-demo -- --list

# 打开预览器，默认展示目录顺序第一个角色
cargo run -p dragonbones-demo

# 指定初始展示的 rig（只改初始选中项，加载顺序不变）
cargo run -p dragonbones-demo -- PlantAnimate
cargo run -p dragonbones-demo -- --demo plant

# 运行可玩关卡
cargo run --release -p dragonbones-game
```

### Signal Yard

![Signal Yard 离屏实机画面](docs/images/signal-yard.png)

在三层平台上躲开巡逻车，朝中继器射击。用 `A` / `D` 移动，`Space` 跳跃，`J` 射击，`C` 或点击角色换装，`F1` 显示骨骼、插槽和包围盒，`R` 重开。

[关卡代码](crates/dragonbones-game/src/level.rs)演示移动时播放上半身攻击、根据帧事件从枪口发射、按世界坐标找最近命中槽。角色状态切换和打断优先级留在游戏层。详见[示例说明](crates/dragonbones-game/README.md)。

### 素材预览器

运行 demo 后是预览器，左侧是动画列表，右侧是 rig 列表，左下是播放控制与进度条：

- 右侧面板：点击按钮切换 rig
- 左侧动画列表：点击动画名直接播放
- 左下控制条：`Resume`/`Pause` 暂停恢复、`-`/`+` 调速（0.125x–8x）、`Loop`/`Once` 切循环、`F1` 开关骨骼调试、`F2` 循环多帧 slot 显示、`F3` 白色 color-offset 闪烁、`x9` 叠加 8 个实例压测
- 进度条：点击任意位置定位到该时间点（暂停状态下保持暂停）
- 状态行：FPS / 速度 / 循环 / 播放状态 / 骨骼数 / 调试 / 压测
- 快捷键：`Space` 暂停恢复，`[`/`]` 或 `-`/`+` 调速，`L` 切循环，`F1` 骨骼调试，`F2` 换显示，`F3` color-offset 闪烁，`M` 压测，`Up`/`Down` 切 rig，`1`–`9` 与 `Left`/`Right` 切动画
- rig 列表与动画组都从 skeleton JSON 动态读取：`assets/<dir>/<dir>_ske.json` 会全部自动加载，新增素材放进 `assets/` 即出现在面板里

可用 rig（目录名即名称，按加载顺序）：

```text
AquaVine | BalloonZombie | BasicZombie | Cactus | Chomper | CrazyDave
DarkKingZombie | DinoRaptor | Dragon | Dragon_Blend | ElectricPea | Gargantuar
GatlingPea | GloomShroom | Marigold | MelonPult | Peashooter | PlantAnimate
Repeater | Rooster_Ani | Rooster_Blend | Rooster_P1 | Shovel | Sunflower
Surface_P1_4 | Torchwood | Wallnut | ZombossHead | 龙
```

别名仍可用：`plant`（PlantAnimate）、`rooster`（Rooster_Ani）、`long`（龙）、`surface`（Surface_P1_4）。

## 工作区

```text
crates/
  dragonbones-core/    # 纯逻辑 core：geom/model/parser/armature/animation/factory
  dragonbones-bevy/    # Bevy 0.20 适配层
  dragonbones-demo/    # Bevy 素材预览器
  dragonbones-game/    # Signal Yard 游戏、独立素材与回归测试
assets/                # DragonBones 素材，每个 rig 一个目录：assets/<rig>/<rig>_{ske,tex}.json + _tex.png
testdata/              # JS 参考实现生成的黄金数据
docs/                  # 需求、阶段指南、模型映射、设计文档
DragonBonesJS/         # 官方 TS 参考运行时（git submodule，pinned commit）
tools/                 # JS 参考数据/黄金数据生成脚本
```

### `dragonbones-core`

- `armature.slots[id.index()]` 按稳定的创建序身份访问；`armature.get_slots()` 返回按绘制顺序遍历的迭代器。需要反向遍历时使用 `.rev()`。
- 实例共享皮肤显示、图集纹理、权重和包围盒数据。换装可继续使用接收自有值的 `replace_*` API；直接编辑共享的素材字段时使用 `Arc::make_mut`。
- 纯 Rust，不依赖 Bevy；所有运行时变换、动画和约束计算保持 `f64`。
- `geom`：`Matrix` / `Transform` / `Point` / `Rectangle` / `ColorTransform`，包含 DragonBones 特有的 skew 语义。
- `parser`：JSON 与 `.dbbin` 二进制解析。
- `armature`：`Bone` / `Slot` / `Surface` / `Constraint` / `PathConstraint`，arena + newtype 索引。
- `animation`：WorldClock、AnimationState、混合、16 类 timeline、事件队列。
- `factory`：`BaseFactory` 装配、缓存帧、replace API。

### `dragonbones-bevy`

适配层采用 [B2 方案](docs/design/bevy_skew_transform.md)。Core 计算插槽仿射矩阵，适配层在 Bevy 传播变换之后直接写入 `GlobalTransform`，保留斜切和翻转。蒙皮网格使用骨架空间，普通图片和非蒙皮网格使用插槽变换。

| 时机 | 游戏系统应该做什么 |
|---|---|
| `Update`，`Setup` 后、`Advance` 前 | 读取 `DragonBonesReadyEvent`，向已就绪的实例发送当帧命令 |
| `Update`，`Advance` 后 | 读取 `DragonBonesAnimationStatus`、`DragonBonesTextureStatus`、动画事件和错误 |
| `PostUpdate`，`SyncTransforms` 后 | 通过 `DragonBonesQuery` 读骨骼和槽的世界矩阵，做点选或线段命中 |
| `PostUpdate`，`SyncAttachments` 后 | 读取枪口、武器或特效挂点的当帧 `GlobalTransform` |

表中集合均属于 `DragonBonesSystems`。启动动作时，`play` 沿用素材次数，`play_loop` 无限循环，`play_once` 单次播放，`play_default` 选择默认片段。整数参数中负数继承素材，`0` 表示无限循环，零帧片段统一播放一次。一次性请求装配成功后，通过 `DragonBonesCommand` 控制实例。销毁请求实体会递归回收子骨架、注册和渲染资源。

- **加载与事件**　Bevy 加载 JSON 骨架及多页图集，Core 也支持 dbbin。装配成功和 PNG 就绪分别报告。事件保留发出实体、角色根实体、片段名、播放身份和原始负载。
- **播放与外观**　支持定位、调速、分层、分组、骨骼遮罩、权重、淡入淡出、同源及跨骨架换肤、单槽替换和共享图集换页。
- **渲染**　支持图片、旋转图集、网格、蒙皮、FFD、Surface、嵌套子骨架、颜色乘子与偏移、全局透明度和槽排序。普通材质按图片与混合模式共享，非零颜色偏移使用独立材质。Normal / Add / Multiply / Screen 使用固定混合，其余需要读取目标像素的模式回退到 Normal。
- **性能**　动画帧缓存、图片网格共享与静止同步跳过分别控制。姿势不变而根节点移动时，只更新必要的世界变换和可见性，复用几何与材质。默认只开启静止同步跳过。
- **边界**　通用动画状态机、编辑器集成和 GPU 蒙皮仍留待后续。运行时创建或替换子骨架显示目前会报告错误，素材自身的子骨架显示切换受支持。

[适配层接入说明](crates/dragonbones-bevy/README.md)覆盖完整示例、错误处理、调度和性能选项。升级现有调用请参照[兼容迁移](docs/design/bevy_public_api_review.md#migration)。

## 测试与参考数据

本项目使用“官方 TS + Node 参考运行”的方式生成黄金数据：

- `DragonBonesJS/`：官方参考实现（git submodule，固定 commit `64b6c69`）；
- `testdata/`：JS 运行时输出的矩阵、姿态、IR、事件等黄金数据；
- `crates/dragonbones-core/tests/`：逐项差分测试；
- `crates/dragonbones-bevy/tests/`：headless `App` 集成测试（槽位/材质/生命周期）；
- `tools/`：生成黄金数据的脚本。

```powershell
cargo test --workspace
```

性能基线用 criterion（基线数字见 [docs/optimization-roadmap.md](docs/optimization-roadmap.md#3-性能基线-已建立-2026-10-29)）：

```powershell
cargo bench -p dragonbones-core   # 解析 / 装配 / advance_time
cargo bench -p dragonbones-bevy   # 1/10/100 armature 的 sync（静态 vs 动画、脏标记 A/B）
```

黄金数据已提交在 `testdata/`，因此 CI 只跑 `cargo fmt --all --check` /
`cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`，
不需要初始化 `DragonBonesJS` submodule。

## 文档

- [素材来源与导入流程](docs/assets.md)
- [需求与阶段规划](docs/requirements.md)
- [TS → Rust 模型映射](docs/model_mapping.md)
- [阶段 0](docs/guide/00-stage0.md) / [1](docs/guide/01-stage1.md) / [2](docs/guide/02-stage2.md) / [3](docs/guide/03-stage3.md) / [4](docs/guide/04-stage4.md) / [5](docs/guide/05-stage5.md) / [6](docs/guide/06-stage6.md)
- [Bevy skew/适配设计调研](docs/design/bevy_skew_transform.md)
- [动画帧缓存、骨骼遮罩与 Bevy 同步优化方案](docs/design/animation_cache_mask_sync.md)
- [Bevy 图片网格共享与运行时性能优化实施计划](docs/design/bevy_mesh_sharing_and_runtime_optimization.md)
- [Core 与 Bevy 第二轮性能评估及修复复测](docs/design/core_bevy_followup_review.md)
- [Bevy 适配层公开 API 评审、实施与迁移](docs/design/bevy_public_api_review.md)
- [性能与产品优化路线图](docs/optimization-roadmap.md)
- [Bevy 适配层 README](crates/dragonbones-bevy/README.md)

## 仓库

<https://github.com/HaroldLoui/DragonBonesRust>

## 致谢

- [DragonBones](https://github.com/DragonBones/DragonBonesJS) 官方运行时与素材
- [PvZ2 Gardendless 素材（PVZ2-Gardendless-Plus-Team .Art）](https://github.com/PVZ2-Gardendless-Plus-Team/PlantsVsZombies2GardendlessPlus.Art)
  —— 原 `Gzh0821/pvzge_web` 的上游，素材版权归 PopCap / EA，仅用于开发参考
- 各素材原作者（demo 内保留版权/作者文字）
