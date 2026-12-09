import type { Animation, Point, Region, RGBA } from "./api.ts";

export type Viewport = { width: number; height: number; dpr: number };
export type Placement = { x: number; y: number; scale: number };
export const STEPS = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128];

export function place(view: Viewport, size: Region, zoom: number | null, pan: Point): Placement {
  const pad = Math.max(2, Math.round(56 * view.dpr));
  const fit = Math.floor(Math.min((view.width - pad) / size.width, (view.height - pad) / size.height));
  const scale = Math.max(1, Math.min(128, Math.round(zoom ?? fit)));
  return {
    x: Math.round((view.width - size.width * scale) / 2 + pan.x),
    y: Math.round((view.height - size.height * scale) / 2 + pan.y),
    scale,
  };
}

export function pointAt(p: Point, image: Placement, region: Region): Point | null {
  const x = Math.floor((p.x - image.x) / image.scale);
  const y = Math.floor((p.y - image.y) / image.scale);
  if (x < 0 || y < 0 || x >= region.width || y >= region.height) return null;
  return { x: x + region.x, y: y + region.y };
}

export function fitFrame(w: number, h: number, animation: Animation | null, sequence: number): Region {
  if (!animation || sequence < 0 || !animation.frames[sequence]) {
    return { x: 0, y: 0, width: w, height: h };
  }
  const { frameWidth: width, frameHeight: height } = animation;
  const columns = Math.max(1, Math.floor(w / width));
  const index = animation.frames[sequence].index;
  return { x: (index % columns) * width, y: Math.floor(index / columns) * height, width, height };
}

export function* line(from: Point, to: Point) {
  let { x, y } = from;
  const dx = Math.abs(to.x - x), dy = -Math.abs(to.y - y);
  const sx = x < to.x ? 1 : -1, sy = y < to.y ? 1 : -1;
  let error = dx + dy;
  while (true) {
    yield { x, y };
    if (x === to.x && y === to.y) break;
    const e = 2 * error;
    if (e >= dy) { error += dy; x += sx; }
    if (e <= dx) { error += dx; y += sy; }
  }
}

export function intersect(a: Region, b: Region): Region | null {
  const x = Math.max(a.x, b.x), y = Math.max(a.y, b.y);
  const width = Math.min(a.x + a.width, b.x + b.width) - x;
  const height = Math.min(a.y + a.height, b.y + b.height) - y;
  return width > 0 && height > 0 ? { x, y, width, height } : null;
}

export function cssRgb([r, g, b]: RGBA) {
  return "#" + [r, g, b].map(c => c.toString(16).padStart(2, "0")).join("");
}

export function rgbaAt(rgba: number[], width: number, { x, y }: Point): RGBA {
  const offset = (y * width + x) * 4;
  return [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]];
}
