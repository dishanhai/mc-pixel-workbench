import type { PixelEdit, Point, Region, RGBA, Snapshot } from "./api.ts";
import { rgbaAt } from "./pixels.ts";

export const MAX_EDITS = 65_536;
const clear: RGBA = [0, 0, 0, 0];
export type Turn = "none" | "horizontal" | "vertical" | "clockwise";
export const validSize = (w: number, h: number) =>
  Number.isInteger(w) && Number.isInteger(h) && w >= 1 && h >= 1 && w <= 8192 && h <= 8192 && w * h <= 1048576;
export const contains = (outer: Region, r: Region) =>
  [r.x, r.y, r.width, r.height].every(Number.isInteger) && r.width > 0 && r.height > 0 &&
  r.x >= outer.x && r.y >= outer.y && r.x + r.width <= outer.x + outer.width && r.y + r.height <= outer.y + outer.height;

export function selectionBetween(a: Point, b: Point): Region {
  return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y),
    width: Math.abs(a.x - b.x) + 1, height: Math.abs(a.y - b.y) + 1 };
}

export function transform(doc: Snapshot, region: Region, selection: Region, target: Point, turn: Turn, copy: boolean, clip: boolean) {
  const rotated = turn === "clockwise";
  const dest = { ...target, width: rotated ? selection.height : selection.width,
    height: rotated ? selection.width : selection.height };
  const fail = (error: string) => ({ dest, edits: [] as PixelEdit[], error });
  if (!contains(region, selection) || ![target.x, target.y].every(Number.isSafeInteger))
    return fail("选区必须在当前画布或源帧内，坐标须为整数。");
  if (!clip && !contains(region, dest)) return fail("目标越界。请调整位置，或明确允许裁剪。");
  const left = Math.max(region.x, dest.x), top = Math.max(region.y, dest.y);
  const right = Math.min(region.x + region.width, dest.x + dest.width);
  const bottom = Math.min(region.y + region.height, dest.y + dest.height);
  if (right <= left || bottom <= top) return fail("目标完全位于画布之外。");
  const edits: PixelEdit[] = [];
  if (turn === "none" && dest.x === selection.x && dest.y === selection.y) return { dest, edits, error: "" };
  const add = (x: number, y: number, rgba: RGBA) => {
    const i = (y * doc.width + x) * 4;
    if (rgba.some((v, k) => v !== doc.rgba[i + k])) edits.push({ x, y, rgba });
  };
  const tooLarge = "变换超过一次撤销可承载的 65,536 个像素；请缩小选区。";
  if (!copy) {
    for (let y = selection.y; y < selection.y + selection.height; y++) {
      for (let x = selection.x; x < selection.x + selection.width; x++) {
        if (x >= left && x < right && y >= top && y < bottom) continue;
        if (!doc.alphaWritable) return fail("RGB 材质不能清空原位置，可使用复制。");
        add(x, y, clear);
        if (edits.length > MAX_EDITS) return fail(tooLarge);
      }
    }
  }
  for (let y = top; y < bottom; y++) {
    for (let x = left; x < right; x++) {
      const u = x - dest.x, v = y - dest.y;
      const sx = rotated ? v : turn === "horizontal" ? selection.width - 1 - u : u;
      const sy = rotated ? selection.height - 1 - u : turn === "vertical" ? selection.height - 1 - v : v;
      add(x, y, rgbaAt(doc.rgba, doc.width, { x: selection.x + sx, y: selection.y + sy }));
      if (edits.length > MAX_EDITS) return fail(tooLarge);
    }
  }
  return { dest, edits, error: "" };
}

export function patchPixels(doc: Snapshot, edits: PixelEdit[]) {
  const rgba = doc.rgba.slice();
  for (const edit of edits) {
    const at = (edit.y * doc.width + edit.x) * 4;
    for (let i = 0; i < 4; i++) rgba[at + i] = edit.rgba[i];
  }
  return rgba;
}

type Change = { before: PixelEdit[]; after: PixelEdit[] };
export type ImageDraft = { doc: Snapshot; undo: Change[]; redo: Change[] };
export function newImage(width: number, height: number, fill: RGBA): ImageDraft {
  if (!validSize(width, height)) throw new Error("图片大小超出支持范围。");
  const rgba = new Array<number>(width * height * 4);
  for (let i = 0; i < rgba.length; i++) rgba[i] = fill[i % 4];
  return { doc: { assetId: "未命名.png", revision: 0, width, height, rgba, writable: true,
    alphaWritable: true, readOnlyReason: null, dirty: true, canUndo: false, canRedo: false,
    animation: null, animationError: null }, undo: [], redo: [] };
}
function update(draft: ImageDraft, pixels: PixelEdit[], undo: Change[], redo: Change[]): ImageDraft {
  return { undo, redo, doc: { ...draft.doc, rgba: patchPixels(draft.doc, pixels),
    revision: draft.doc.revision + 1, canUndo: !!undo.length, canRedo: !!redo.length } };
}
export function editDraft(draft: ImageDraft, edits: PixelEdit[]): ImageDraft {
  if (edits.length > MAX_EDITS) throw new Error("单次编辑超出 65,536 像素。");
  const before: PixelEdit[] = [], after: PixelEdit[] = [];
  for (const { x, y, rgba } of edits) {
    const original = rgbaAt(draft.doc.rgba, draft.doc.width, { x, y });
    if (rgba.some((v, i) => v !== original[i])) { before.push({ x, y, rgba: original }); after.push({ x, y, rgba }); }
  }
  if (!after.length) return draft;
  const undo = [...draft.undo, { before, after }];
  let count = undo.reduce((n, c) => n + c.after.length, 0);
  while (undo.length > 64 || count > 262144) count -= undo.shift()!.after.length;
  return update(draft, after, undo, []);
}
export function stepDraft(draft: ImageDraft, redo: boolean): ImageDraft {
  const change = (redo ? draft.redo : draft.undo).at(-1);
  if (!change) return draft;
  return redo ? update(draft, change.after, [...draft.undo, change], draft.redo.slice(0, -1))
    : update(draft, change.before, draft.undo.slice(0, -1), [...draft.redo, change]);
}
