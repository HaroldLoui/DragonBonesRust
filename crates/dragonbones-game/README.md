# Signal Yard

一个完整的单关卡 Bevy 2D 示例，展示 `dragonbones-bevy` 的加载、播放、分层混合、事件、挂点、命中与换装。直接依赖只有 `bevy` 和 `dragonbones-bevy`，素材随本 crate 提供。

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

更多接口见[适配层说明](../dragonbones-bevy/README.md)。
