import fs from "node:fs";
import assert from "node:assert/strict";
import { db, createFactory, createFactoryFromBinary, buildArmature } from "./dbharness.mjs";

// Fixture provenance: assets/龙 exported with DragonBones Tools 0.1.2, db2 -t binary.
// In a temporary copy of out/action/toBinary.js, change the legacy animation.ffd
// loop to timelines.push(dbft.TimelineType.SlotDeform, createDeformTimeline(timeline)).
// The published exporter omits type 22 before the offset; JS then ignores FFD.
// No modification to the reference player or source rig is needed.
const binary = "testdata/dbbin/weighted_dragon.dbbin";
const atlas = "assets/龙/龙_tex.json";
const snapshots = {};
for (const [name, factory] of [
  ["binary", createFactoryFromBinary(binary, atlas, "dragon").factory],
  ["json", createFactory("assets/龙/龙_ske.json", atlas, "dragon").factory],
]) {
  const armature = buildArmature(factory, "armatureName", "dragon");
  const frames = [];
  for (let frame = 0; frame <= 22; frame++) {
    if ([0, 1, 15, 22].includes(frame)) {
      const slots = {};
      for (const slot of armature.getSlots().filter(slot => slot._geometryData)) {
        slot._renderDisplay = { vertices: [] };
        db.PixiSlot.prototype._updateMesh.call(slot);
        const vertices = slot._renderDisplay.vertices;
        if (!vertices.length || !vertices.every(Number.isFinite)) throw Error(slot.name);
        slots[slot.name] = vertices.map(Math.fround);
      }
      frames.push({frame, slots});
    }
    if (frame === 0) armature.animation.gotoAndPlayByTime("stand", 0, -1);
    factory._dragonBones.advanceTime(1 / 24);
  }
  snapshots[name] = frames;
}
assert.deepEqual(snapshots.binary, snapshots.json);
fs.writeFileSync("testdata/dbbin/weighted_dragon_vertices.json", JSON.stringify(snapshots.json));
