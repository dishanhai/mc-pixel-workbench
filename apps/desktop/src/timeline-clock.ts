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

/** Presentation reference only: Minecraft runs at 20 ticks/s at full nominal speed. */
const MS_PER_TICK = 50;
const MAX_TIMER_MS = 2_147_483_647;

type PlaybackEnvironment = {
  now: () => number;
  arm: (callback: () => void, delay: number) => number;
  disarm: (timer: number) => void;
  hidden: () => boolean;
  observeVisibility: (callback: () => void) => () => void;
};

/** Loop source steps without interpolation; only one boundary timer is armed. */
export function playTimeline(
  boundaries: number[], initialTick: number,
  onTick: (tick: number) => void, onHiddenPause: () => void,
  env: PlaybackEnvironment,
): () => void {
  const total = boundaries.at(-1) ?? 0;
  if (boundaries.length < 3 || total <= 0) return () => {};
  if (env.hidden()) {
    onHiddenPause();
    return () => {};
  }
  const origin = env.now();
  const firstTick = initialTick >= 0 && initialTick < total ? initialTick : 0;
  let stopped = false;
  let timer: number | undefined;
  const stop = () => {
    if (stopped) return;
    stopped = true;
    if (timer !== undefined) env.disarm(timer);
    unobserve();
  };
  function pauseIfHidden() {
    if (!stopped && env.hidden()) {
      stop();
      onHiddenPause();
    }
  }
  const unobserve = env.observeVisibility(pauseIfHidden);
  function advance() {
    if (stopped) return;
    pauseIfHidden();
    if (stopped) return;
    timer = undefined;
    const elapsed = Math.max(0, env.now() - origin);
    const phase = firstTick * MS_PER_TICK + elapsed;
    const position = Math.floor(phase / MS_PER_TICK) % total;
    const remainder = phase % MS_PER_TICK;
    const nextBoundary = boundaries[atTick(boundaries, position) + 1];
    const delay = Math.min(MAX_TIMER_MS, Math.max(1, (nextBoundary - position) * MS_PER_TICK - remainder));
    if (position !== initialTick || elapsed > 0) onTick(position);
    if (!stopped) timer = env.arm(advance, delay);
  }
  advance();
  return stop;
}
