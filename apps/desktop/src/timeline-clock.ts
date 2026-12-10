import type { Animation, Region } from "./api.ts";

export function sourceRegion(width: number, height: number, animation: Animation | null, source: number): Region {
  if (!animation || source < 0) return { x: 0, y: 0, width, height };
  const columns = width / animation.frameWidth;
  return {
    x: source % columns * animation.frameWidth,
    y: Math.floor(source / columns) * animation.frameHeight,
    width: animation.frameWidth,
    height: animation.frameHeight,
  };
}

export function starts(animation: Animation) {
  let tick = 0;
  return [...animation.frames.map(frame => {
    const start = tick;
    tick += frame.time;
    return start;
  }), tick];
}

/** The caller chooses whether to loop. Saved vs draft uses the same absolute tick. */
export function atTick(boundaries: number[], tick: number) {
  let lo = 0, hi = boundaries.length - 1;
  if (tick < 0 || tick >= boundaries[hi]) return -1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >>> 1;
    if (boundaries[mid] <= tick) lo = mid;
    else hi = mid;
  }
  return lo;
}

export function parseTicks(text: string): number | undefined {
  if (!/^\d+$/.test(text)) return;
  const ticks = Number(text);
  if (ticks > 0 && ticks <= 2_147_483_647) return ticks;
}
