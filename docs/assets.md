# DragonBones 素材来源与导入

本仓库 `assets/` 里的 DragonBones 素材来自公开工程。本文记录来源、版权与导入规范。

## 来源

- **DragonBones 官方项目**：官方示例与运行时素材。
- **PvZ2 Gardendless**：`assets/` 中的 PvZ2 系列素材（含 `PlantAnimate` 及 21 套 rig）源自上游仓库
  [`PVZ2-Gardendless-Plus-Team/PlantsVsZombies2GardendlessPlus.Art`](https://github.com/PVZ2-Gardendless-Plus-Team/PlantsVsZombies2GardendlessPlus.Art)
  @ `ecbcf8b`。该仓库公开可用，1287 个 rig 目录均为 DragonBones 5.5 导出物：每套含
  `skeleton.json` + `atlas.json` + `_textures/<uuid>.png`（git-lfs）。`PlantAnimate` 对应的
  `plants_PeashooterPLANT/skeleton.json` 与仓库内 `PlantAnimate_ske.json` 是同一份数据（`skeleton.name`
  同为 `PlantAnimate`，6 条动画为 `Idle / Shoot / Death / Food / Water / Random`），因此 `.Art` 就是它的上游。

## 三件套规范（导入前必读）

`dragonbones-bevy` 的 `AtlasAssetLoader` 把 `tex.json` 的 `imagePath` 解析为**相对 tex.json 所在目录**，
所以 `assets/` 下每个 rig 一个同名目录，`imagePath` 保持纯文件名即可：

```text
assets/<Name>/<Name>_ske.json      # DragonBones skeleton（version 5.5）
assets/<Name>/<Name>_tex.json      # 图集描述，imagePath 必须等于 "<Name>_tex.png"
assets/<Name>/<Name>_tex.png       # 图集贴图，尺寸必须与 tex.json 的 width/height 一致
```

- 少数 rig 共用一张贴图（如 `Dragon_Blend` 的 `imagePath` 是 `Dragon_tex.png`、
  `Rooster_Blend` 是 `Rooster_Ani_tex.png`）：在各自目录里放一份同名 PNG 副本即可，
  `imagePath` 不要写路径。
- `_ske.json` 里的 `armature[].name` 才是骨架名，和文件名无关（例如
  `Peashooter/Peashooter_ske.json` 的 `skeleton.name` 是 `PlantAnimate`，armature 是 `Peashooter`）。
- 多 armature 文件很常见（一个 JSON 里既有植物本体，也有装饰/弹道）；demo 只需选一个 armature，
  但 `assets_smoke` 会把文件内全部 armature 都装配一遍。
- 图集贴图不要带 trim/rotation 之外的二次加工；PNG 尺寸与 `tex.json` 的 `width/height` 不一致会导致
  UV 偏移。

## 再导入更多素材

`.Art` 仓库的 rig 都可以用同一套流程导入：

```powershell
# 1. 浅克隆（git-lfs 拉贴图，完整 checkout 约 1.6GB）
gh repo clone PVZ2-Gardendless-Plus-Team/PlantsVsZombies2GardendlessPlus.Art -- --depth 1

# 2. 用仓库根的 _index.json 找到目标 rig 目录，例如 plants_ChomperPLANT
#    目录内：skeleton.json、atlas.json、_textures/<cocos-uuid>.png

# 3. 复制并改名，自动写入 assets/<Target>/<Target>_{ske,tex}.json + _tex.png
python tools/import_rig.py --rig-dir <clone>/plants_ChomperPLANT --target Chomper

# 4. 无需改 demo 代码：启动时自动扫描 assets/<Target>/，新目录会出现在 UI 面板里
#    （想默认展示它：cargo run -p dragonbones-demo -- <Target>）

# 5. 生成黄金数据并跑测试
node tools/gen_ir_binary.mjs
cargo test --workspace
```

`tools/import_rig.py` 会完成命名规范化、`imagePath` 改写、AABB 居中/缩放计算和 match 分支生成。

## 版权

`.Art` 仓库的素材版权归 PopCap Games / PopCap Games (Shanghai) / Electronic Arts 所有，
上游仓库明确说明“仅供开发参考、不由该仓库授权”。本仓库引用这些素材仅用于 DragonBones
运行时的开发与测试对拍，demo 不用于商业分发。
