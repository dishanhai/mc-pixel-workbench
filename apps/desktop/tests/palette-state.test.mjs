import { test } from "node:test";
import assert from "node:assert/strict";
import {
  moveId, nextRecent, paletteContext, paletteQueryKey, paletteScope, parseHex, pickHit,
  retainSwatchOrder, rgbaHex,
} from "../src/palette-state.ts";

const animation = { frameWidth: 2, frameHeight: 2, interpolate: true, frames: [
  { index: 0, time: 1 }, { index: 1, time: 3 }, { index: 0, time: 1 },
] };

test("source-frame scope derives from the editing step, not preview playback", () => {
  assert.deepEqual(paletteScope(animation, 0, false), { kind: "frame", frameIndex: 0 });
  assert.deepEqual(paletteScope(animation, 1, false), { kind: "frame", frameIndex: 1 });
  assert.deepEqual(paletteScope(animation, 2, false), { kind: "frame", frameIndex: 0 });
  assert.deepEqual(paletteScope(animation, 1, true), { kind: "source_sheet" });
  assert.deepEqual(paletteScope(animation, -1, false), { kind: "source_sheet" });
  assert.deepEqual(paletteScope(null, 0, false), { kind: "source_sheet" });
});

test("workspace, revision, source frame, source sheet and page are separate cache keys", () => {
  const frame = paletteScope(animation, 0, false);
  const key = paletteContext(1, "asset.png", frame);
  assert.notEqual(paletteContext(2, "asset.png", frame), key);
  assert.notEqual(paletteContext(1, "other.png", frame), key);
  assert.notEqual(paletteContext(1, "asset.png", paletteScope(animation, 1, false)), key);
  assert.notEqual(paletteContext(1, "asset.png", paletteScope(animation, 0, true)), key);
  assert.equal(paletteContext(1, "asset.png", paletteScope(animation, 2, false)), key);
  assert.notEqual(paletteQueryKey(key, 1, 0), paletteQueryKey(key, 2, 0));
  assert.notEqual(paletteQueryKey(key, 1, 0), paletteQueryKey(key, 1, 64));
});

test("hex input keeps every bit of alpha, without normalizing hidden RGB", () => {
  const exact = [16, 32, 48, 128];
  assert.deepEqual(parseHex("#10203080"), exact);
  assert.equal(rgbaHex(exact), "#10203080");
  assert.deepEqual(parseHex(" #abcdef "), [171, 205, 239, 255]);
  assert.deepEqual(parseHex("#ffffff00"), [255, 255, 255, 0]);
  for (const invalid of ["control", "#10", "#1020308", "#102030GG", "#102030800", "rgb(16,32,48)"]) {
    assert.equal(parseHex(invalid), null);
  }
});

test("swatch positions survive local strokes and new colors follow existing survivors", () => {
  const a = { rgba: "#102030FF", count: 3 };
  const b = { rgba: "#10203080", count: 2 };
  const c = { rgba: "#00FF00FF", count: 1 };
  const changed = { ...b, count: 4 };
  assert.deepEqual(retainSwatchOrder([a, b], [changed, a, c]), [a, changed, c]);
  assert.deepEqual(retainSwatchOrder([a, b, c], [changed, a]), [a, changed]);
});

test("recent colors are an exact bounded MRU; erasing does not enter it", () => {
  let recent = [];
  for (let i = 1; i <= 10; i++) recent = nextRecent(recent, [i, 0, 0, 255]);
  assert.equal(recent.length, 8);
  assert.equal(recent[0], "#0A0000FF");
  assert.equal(recent.at(-1), "#030000FF");
  const alpha = nextRecent(recent, [10, 0, 0, 128]);
  assert.deepEqual(alpha.slice(0, 2), ["#0A000080", "#0A0000FF"]);
  assert.strictEqual(nextRecent(alpha, [230, 2, 3, 0]), alpha);
  assert.equal(nextRecent(alpha, [10, 0, 0, 255]).filter(hex => hex === "#0A0000FF").length, 1);
});

test("manual order has no effect at endpoints or if the group changed", () => {
  const items = ["a", "b", "c"];
  assert.deepEqual(moveId(items, "a", 1), ["b", "a", "c"]);
  assert.deepEqual(moveId(items, "c", -1), ["a", "c", "b"]);
  assert.strictEqual(moveId(items, "a", -1), items);
  assert.strictEqual(moveId(items, "d", 1), items);
});

test("a swatch release over the adjacent canvas is not a color pick", () => {
  const swatch = { left: 800, top: 100, right: 828, bottom: 128 };
  assert.equal(pickHit(swatch, 801, 100), true);
  assert.equal(pickHit(swatch, 799, 110), false);
  assert.equal(pickHit(swatch, 828, 110), false);
  assert.equal(pickHit(swatch, 807, 130), false);
});
