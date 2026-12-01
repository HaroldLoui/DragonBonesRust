import fs from "node:fs";
import {db} from "./dbharness.mjs";

// Supply complete world vertices to isolate curve sampling from D-6.12.
const path = new db.PathConstraint();
const count = 15;
path._armature = {armatureData:{parent:{intArray:[count]}}};
path._pathGlobalVertices = Array.from({length:count}, (_,i)=>[10*i,20*Math.sin(0.7*i)]).flat();
const display = {closed:false,constantSpeed:true,geometry:{offset:0}};
const cases = [];
for (const position of [0, 0.25, 0.5]) {
  path.position = position;
  path._spaces = [0, 0.25, 0.25];
  path._computeBezierCurve(display, 3, true, true, true);
  const positions = path._positions.slice(0,9);
  if (!positions.every(Number.isFinite)) throw Error("non-finite reference");
  cases.push({position, positions});
}
fs.writeFileSync("testdata/golden_path/percent_samples.json",JSON.stringify(cases,null,2));
