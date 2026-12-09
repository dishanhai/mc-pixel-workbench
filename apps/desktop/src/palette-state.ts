import type { Animation, PaletteColor, PaletteScope, RGBA } from "./api.ts";

export const PALETTE_PAGE_SIZE = 64;

export function rgbaHex(rgba: RGBA): string {
  return "#" + rgba.map(value => value.toString(16).padStart(2, "0")).join("").toUpperCase();
}

export function parseHex(text: string): RGBA | null {
  const hex = text.trim();
  if (!/^#[0-9a-f]{6}(?:[0-9a-f]{2})?$/i.test(hex)) return null;
  return [
    parseInt(hex.slice(1, 3), 16), parseInt(hex.slice(3, 5), 16),
    parseInt(hex.slice(5, 7), 16), hex.length === 9 ? parseInt(hex.slice(7, 9), 16) : 255,
  ];
}

/** Preview playback intentionally does not participate in the selected source frame. */
export function paletteScope(animation: Animation | null, editStep: number, showSheet: boolean): PaletteScope {
  const frame = animation?.frames[editStep];
  return frame && !showSheet ? { kind: "frame", frameIndex: frame.index } : { kind: "source_sheet" };
}

export function paletteContext(sessionId: number, assetId: string, scope: PaletteScope): string {
  return JSON.stringify([sessionId, assetId, scope.kind, scope.kind === "frame" ? scope.frameIndex : null]);
}

export function paletteQueryKey(context: string, revision: number, offset: number): string {
  return JSON.stringify([context, revision, offset]);
}

/** Keep surviving colors where the user last saw them; new colors enter at the end. */
export function retainSwatchOrder(previous: PaletteColor[], incoming: PaletteColor[]): PaletteColor[] {
  const remaining = new Map(incoming.map(color => [color.rgba, color]));
  const stable: PaletteColor[] = [];
  for (const color of previous) {
    const next = remaining.get(color.rgba);
    if (next) {
      stable.push(next);
      remaining.delete(color.rgba);
    }
  }
  return stable.concat([...remaining.values()]);
}

export function nextRecent(previous: string[], rgba: RGBA): string[] {
  if (!rgba[3]) return previous;
  const hex = rgbaHex(rgba);
  return [hex, ...previous.filter(item => item !== hex)].slice(0, 8);
}

export function moveId(ids: string[], id: string, distance: -1 | 1): string[] {
  const from = ids.indexOf(id);
  const to = from + distance;
  if (from < 0 || to < 0 || to >= ids.length) return ids;
  const next = ids.slice();
  [next[from], next[to]] = [next[to], next[from]];
  return next;
}

type HitRect = Pick<DOMRectReadOnly, "left" | "right" | "top" | "bottom">;

export function pickHit(rect: HitRect, x: number, y: number): boolean {
  return x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom;
}
