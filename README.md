# DragonBonesRust

[![CI](https://github.com/HaroldLoui/DragonBonesRust/actions/workflows/ci.yml/badge.svg)](https://github.com/HaroldLoui/DragonBonesRust/actions/workflows/ci.yml)

用 Rust 重写 [DragonBones](https://github.com/DragonBones/DragonBonesJS) 运行时核心，并提供 Bevy 2D 适配层。

目标不是做一个简化版，而是**逐项对齐官方 TS 运行时的数值语义**：core 全程 `f64`、arena + 索引、对象生命周期与脏标记按 TS 源码建模；再通过 Bevy 适配层在 Bevy 0.20 中播放龙骨骼动画。

![DragonBonesRust demo](docs/images/dragonbones-demo.png)

## 当前状态

| 部分 | 状态 |
|---|---|
| `dragonbones-core` | 阶段 0–6 已完成：geom/model/parser/runtime/animation/constraints/cache，JSON 与 dbbin 两条数据路径，JS 黄金数据差分 |
| `dragonbones-bevy` | Bevy 0.20 适配层：资源加载、armature/slot 实体、`GlobalTransform` 直写、image/mesh/蒙皮/FFD、颜色与 offset、z 排序、时间驱动；运行时换装/换显示/换图集、seek/loop/layer/fade、slot tint/visible、armature alpha/flip、child armature 事件、bone attachment、多 atlas、跨骨架 z 分带；despawn → dispose 生命周期、按 atlas 共享材质 + 顶点色 |
| `dragonbones-demo` | 可运行 demo：启动时自动扫描 `assets/` 下全部 rig，UI 面板中切换 rig 与动画组 |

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

> 版本：本地开发使用 **Rust 1.99.1**（已固定到 `rust-toolchain.toml`）、**Bevy 0.20.0**。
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

# 直接运行：加载 assets/ 下全部 rig，默认展示加载顺序第一个
cargo run -p dragonbones-demo

# 指定初始展示的 rig（只改初始选中项，加载顺序不变）
cargo run -p dragonbones-demo -- PlantAnimate
cargo run -p dragonbones-demo -- --demo plant
```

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
  dragonbones-demo/    # Bevy demo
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

采用 **B2 方案**：core 已经算好每个 slot 的 `global_transform_matrix`，适配层把它转成 `Affine3A`，在 `PostUpdate` 中直接写 Bevy `GlobalTransform`：

```text
TransformSystems::Propagate
  → DragonBonesSystems::SyncTransforms
  → VisibilitySystems::CalculateBounds / UpdateFrusta / CheckVisibility
  → render extraction
```

这样：

- skew 不需要顶点烘焙；
- 标准 `Mesh2d` 的裁剪、排序和 batching 仍然可用；
- 蒙皮 mesh 在 armature 空间重建顶点，非蒙皮 mesh 使用 slot 局部矩阵；
- 每帧先比对 armature pose hash + root affine：pose 未变的角色整骨架跳过同步（root 移动时 Bevy 会重写子实体 GT，因此 root 变化仍会触发全量写）。

更多细节见 [crates/dragonbones-bevy/README.md](crates/dragonbones-bevy/README.md)。

## 已实现 / 未完成

已实现：

- `_ske.json` / `_tex.json` / `_tex.png` 资源加载
- armature root + slot 实体映射；root 实体 despawn 时回收 core arena、skeleton/atlas 注册与 mesh/material 资产
- image slot、非蒙皮 mesh、蒙皮 weighted mesh、FFD deform
- 颜色乘子 + global alpha：按 `(atlas, blend)` 共享自定义 `Material2d`，per-slot 颜色写入顶点色（offset 暂忽略）
- blend mode：Normal / Add / Multiply / Screen 走固定管线混合状态；Overlay 等需要读目标像素的模式暂回退 Normal
- 按 core 排序结果写 z，使用 Bevy 透明 phase 排序
- 每帧 O(slots) 的 slot 索引（`SlotIdx` → 顺序映射），不再逐 slot 线性查找
- armature 级脏标记（pose hash）：静态/暂停的角色跳过全量 slot 同步，可用 `DragonBonesSyncConfig` 关闭
- 动画事件（start / complete / loopComplete / frameEvent / soundEvent …）转发为 Bevy `Message`：`DragonBonesEvent`
- 运行时动画命令 API：`DragonBonesCommand` message 支持 play / play_config（fade、起始位置、速度、播放次数）/ stop / pause / resume / set_speed，命令在当帧 advance 之前生效
- `rotated: true` 图集区域（内容宽高互换 + UV 旋转，对齐 Phaser/Cocos 参考适配器）
- Surface mesh 逐顶点变形（父骨为 Surface 的 mesh display，按 Surface 分片仿射矩阵 warp）
- child armature 子骨架 display（嵌套 root 实体、随父 slot 世界矩阵、可见性沿父链、despawn 递归回收）
- Bevy UI 动画列表 + 键盘切换
- 29 个素材：全部通过 `assets_smoke`（解析/装配/推进）与 `ir_binary`（对官方 TS 运行时
  `data.binary` 字节对拍）；27 个 demo 入口中，原 6 个已目视验证，新增 21 个 PvZGE 素材已接入 demo

待做（后续打磨）：

- 动画状态机（layer / group / transition / priority）与运行中 seek
- Overlay / Darken / Lighten 等需要读渲染目标的 blend mode（当前回退 Normal）
- 替换贴图 / replace skin 换装
- 合批 / GPU skinning 等性能优化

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
- [性能与产品优化路线图](docs/optimization-roadmap.md)
- [Bevy 适配层 README](crates/dragonbones-bevy/README.md)

## 仓库

<https://github.com/HaroldLoui/DragonBonesRust>

## 致谢

- [DragonBones](https://github.com/DragonBones/DragonBonesJS) 官方运行时与素材
- [PvZ2 Gardendless 素材（PVZ2-Gardendless-Plus-Team .Art）](https://github.com/PVZ2-Gardendless-Plus-Team/PlantsVsZombies2GardendlessPlus.Art)
  —— 原 `Gzh0821/pvzge_web` 的上游，素材版权归 PopCap / EA，仅用于开发参考
- 各素材原作者（demo 内保留版权/作者文字）
