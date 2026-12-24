# Signal Yard

一个完整的单关卡 Bevy 2D 示例，直接依赖只有 `bevy` 和 `dragonbones-bevy`。在仓库根目录运行以下命令即可启动，素材随本 crate 提供。

```sh
cargo run --release -p dragonbones-game
```

![Signal Yard 射击画面](../../docs/images/signal-yard.png)

**目标**　在三层平台上分别击中一枚橙色中继器。武器沿朝向水平射击。可以先向右射击，再跳到中层向左射击，最后登上高台朝右射击。地面巡逻车会造成伤害。三次受击后角色倒地，按 `R` 重试。

| 按键 | 操作 |
|---|---|
| `A` / `D` 或 ← / → | 移动和转向 |
| `Space`、`W` 或 ↑ | 跳跃，可以从下方穿过平台 |
| `J` | 射击，允许边走边打或在空中射击 |
| `C` 或鼠标左键点击角色 | 切换蓝色与琥珀色外观 |
| `F1` | 开关骨骼、插槽和包围盒 |
| `R` | 销毁本轮实体并重建关卡 |

## 从哪里看游戏接入

1. [main.rs](src/main.rs) 的 `Yard::build` 展示调度顺序。`spawn_round` 装配角色和枪口挂点，`configure_playback` 在装配成功后申请 24 Hz 姿势缓存，`diagnostics` 处理结构化错误并等待图集图片。右上角的动作名、进度来自 `DragonBonesAnimationStatus`。
2. [level.rs](src/level.rs) 的 `move_pilot` 负责状态切换。移动和跳跃使用第 0 层，射击使用第 1 层的 `arm` 子树。受击或死亡会打断两层。控制逻辑只在进入新状态时发播放命令。
3. [yard_ske.json](assets/yard_ske.json) 在 `fire` 片段的第 2 个帧间隔后发出 `pulse`。`fire` 按实体和状态身份过滤消息，从当帧 `muzzle` 挂点发出射线，选取最近的线段命中。攻击结束时仅淡出对应的射击状态。
4. `change_suit` 通过世界坐标点选包围盒，发出 `replace_skin`。它与 `fire` 都排在 `PostUpdate` 的 `SyncAttachments` 后，此时写入的动画命令在下一次 `Advance` 生效。
5. [tests.rs](src/tests.rs) 在四种网格共享和静止同步开关组合下验证换装、移动、射击、跳跃、通关和重开。另有受击、死亡和真实键盘消息测试。

```sh
cargo test --locked -p dragonbones-game
# 需要图形设备，可选设置 DB_SCREENSHOTS 指向已存在的目录保存三张截图
cargo test --release --locked -p dragonbones-game -- --ignored
```

## 自带素材

[场景](art/yard.svg)和[图集](art/yard_tex.svg)是示例的原始矢量图。[图集描述](assets/yard_tex.json)与骨架使用 `assets/` 下的 PNG。仅在修改源图后才需要重新导出，在本 crate 目录执行以下命令即可。

```sh
rsvg-convert art/yard.svg -o assets/yard.png
rsvg-convert art/yard_tex.svg -o assets/yard_tex.png
```

更多接口见[适配层说明](../dragonbones-bevy/README.md)和[公开 API 实施记录](../../docs/design/bevy_public_api_review.md#implementation)。
