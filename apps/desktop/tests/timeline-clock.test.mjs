import { test } from "node:test";
import assert from "node:assert/strict";
import { atTick, starts, parseTicks, sourceRegion } from "../src/timeline-clock.ts";

test("A B A treats steps independently and compares at the same absolute tick", () => {
  const animation = { frameWidth: 2, frameHeight: 2, frames: [{index:0,time:2},{index:1,time:2},{index:0,time:5}] };
  const original = starts(animation);
  animation.frames[2].time = 9;
  const draft = starts(animation);
  assert.deepEqual(draft, [0,2,4,13]);
  assert.equal(atTick(draft, 10), 2);
  assert.equal(atTick(original, 10), -1);
  assert.equal(atTick(draft, 2), 1);
  assert.deepEqual(sourceRegion(2, 6, animation, 2), {x:0,y:4,width:2,height:2});
});

test("positive Minecraft tick integers only", () => {
  for (const invalid of ["","0","-1","1.5","1e3","2147483648"]) assert.equal(parseTicks(invalid), undefined);
  assert.equal(parseTicks("25"), 25);
  assert.equal(parseTicks("2147483647"), 2147483647);
});
