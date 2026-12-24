# DragonBonesRust

[![CI](https://github.com/HaroldLoui/DragonBonesRust/actions/workflows/ci.yml/badge.svg)](https://github.com/HaroldLoui/DragonBonesRust/actions/workflows/ci.yml)

用 Rust 重写 [DragonBones](https://github.com/DragonBones/DragonBonesJS) 运行时核心，并提供 Bevy 0.20 的 2D 适配层。Core 用 `f64` 计算变换、约束、混合与事件，行为对照官方 TS 运行时与黄金差分测试；Bevy 游戏通过 ECS 组件、消息和查询接入。

![DragonBonesRust demo](docs/images/dragonbones-demo.png)

## 组成

- `crates/dragonbones-core`：纯 Rust 运行时核心，不依赖 Bevy。负责几何、模型、解析（JSON / dbbin）、骨架、动画与约束。
- `crates/dragonbones-bevy`：Bevy 0.20 适配层，负责加载、播放控制、事件、空间查询、渲染与回收。接入说明见[适配层 README](crates/dragonbones-bevy/README.md)。
- `crates/dragonbones-demo`：素材预览器，扫描 `assets/` 并播放选中的骨架。
- `crates/dragonbones-game`：[Signal Yard](crates/dragonbones-game/README.md) 可玩示例，只直接依赖 Bevy 与适配层。
- `DragonBonesJS/`：官方 TS 参考运行时（git submodule），只在重新生成参考数据时需要。

## 运行

```powershell
cargo run -p dragonbones-demo             # 打开素材预览器
cargo run --release -p dragonbones-game  # 运行可玩示例
cargo test --workspace                   # 运行全部测试
```

## 许可与致谢

代码以 MIT / Apache-2.0 双许可发布。DragonBones 运行时与素材来自官方项目；其余随仓库分发的素材仅用于开发与测试对拍，来源与版权说明见 [docs/assets.md](docs/assets.md)。
