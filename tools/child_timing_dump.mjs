import fs from "node:fs";
import {createFactory, buildArmature, installRecorder} from "./dbharness.mjs";
const base = "testdata/synthetic/features/child_timing";
const {factory} = createFactory(base + ".json", "testdata/synthetic/synthetic_tex.json", "timing");
const parent = buildArmature(factory, "parent", "timing");
const child = parent.getSlot("slot").childArmature;
const events = [];
const frames = [];
for (const [index, arm] of [parent, child].entries()) installRecorder(arm, events, index);
parent.animation.play("walk", -1);
for (let frame = 0; frame <= 2; frame++) {
  if (frame) factory._dragonBones.advanceTime(1 / 24);
  frames.push({times:[parent, child].map(a=>a.animation.getState("walk")?.currentTime ?? null),
    events:events.splice(0).map(e=>[e.armature,e.type])});
}
fs.writeFileSync(base + "_js.json", JSON.stringify(frames,null,2));
