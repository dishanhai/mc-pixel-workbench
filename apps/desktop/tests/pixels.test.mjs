import assert from "node:assert/strict";
import test from "node:test";
import { fitFrame, intersect, line, place, pointAt, rgbaAt } from "../src/pixels.ts";

test("physical pixel mapping stays a square grid at non-integer device ratios", () => {
  for (const dpr of [1, 1.5, 2]) {
    const region = { x: 0, y: 16, width: 16, height: 16 };
    const view = { width: Math.round(437 * dpr), height: Math.round(287 * dpr), dpr };
    const image = place(view, region, null, { x: -40, y: 19 });
    assert.ok(Number.isInteger(image.scale));
    assert.deepEqual(pointAt({ x: image.x, y: image.y }, image, region), { x: 0, y: 16 });
    assert.deepEqual(pointAt({ x: image.x + image.scale * 16 - 0.01, y: image.y + image.scale * 16 - 0.01 }, image, region), { x: 15, y: 31 });
    assert.equal(pointAt({ x: image.x + image.scale * 16, y: image.y }, image, region), null);
  }
});
test("source frame coordinates follow the metadata order, including repeats", () => {
  const animation = { frameWidth: 16, frameHeight: 16, frames: [
    { index: 3, time: 5 }, { index: 0, time: 1 }, { index: 3, time: 2 },
  ], interpolate: false };
  assert.deepEqual(fitFrame(32, 32, animation, 0), { x: 16, y: 16, width: 16, height: 16 });
  assert.deepEqual(fitFrame(32, 32, animation, 2), fitFrame(32, 32, animation, 0));
  assert.deepEqual(fitFrame(32, 32, animation, -1), { x: 0, y: 0, width: 32, height: 32 });
});
test("diagonal stroke fills adjacent coordinates and both endpoints", () => {
  const forward = [...line({ x: 1, y: 2 }, { x: 4, y: 9 })];
  const reverse = [...line({ x: 4, y: 9 }, { x: 1, y: 2 })];
  assert.equal(forward.length, 8);
  assert.deepEqual(forward, reverse.reverse());
  assert.deepEqual([...line({ x: 5, y: 5 }, { x: 5, y: 5 })], [{ x: 5, y: 5 }]);
});
test("sampler retains hidden RGB from document bytes, never canvas readback", () => {
  assert.deepEqual(rgbaAt([0,0,0,0, 43,65,87,0], 2, { x: 1, y: 0 }), [43,65,87,0]);
});
test("difference bounding box clips against the active source frame", () => {
  assert.deepEqual(intersect({ x: 0, y: 14, width: 8, height: 5 },
    { x: 0, y: 16, width: 16, height: 16 }), { x: 0, y: 16, width: 8, height: 3 });
  assert.equal(intersect({ x: 1, y: 0, width: 4, height: 8 },
    { x: 0, y: 16, width: 16, height: 16 }), null);
});
