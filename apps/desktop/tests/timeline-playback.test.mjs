import { test } from "node:test";
import assert from "node:assert/strict";
import { atTick, playTimeline } from "../src/timeline-clock.ts";

function environment() {
  let timestamp = 0, hidden = false, nextId = 0;
  const timers = new Map(), listeners = new Set();
  return {
    now: () => timestamp,
    hidden: () => hidden,
    arm: (run, delay) => { timers.set(++nextId, { run, due: timestamp + delay }); return nextId; },
    disarm: id => { timers.delete(id); },
    observeVisibility: callback => { listeners.add(callback); return () => { listeners.delete(callback); }; },
    visibility(next) { hidden = next; for (const listener of [...listeners]) listener(); },
    next() { assert.equal(timers.size, 1); return timers.values().next().value; },
    jumpTo(at) { timestamp = at; for (const [id,timer] of [...timers]) { if (timer.due <= at) {timers.delete(id); timer.run();} } },
    checkIdle() { assert.equal(timers.size, 0); assert.equal(listeners.size, 0); },
  };
}

test("clock skips missed timer boundaries and wraps with nominal Minecraft tick", () => {
  const env = environment(), positions = [];
  const starts = [0,1,3,6], physical = [4,1,4];
  const stop = playTimeline(starts, 0, tick => positions.push([tick, physical[atTick(starts,tick)]]), assert.fail, env);
  assert.equal(env.next().due, 50);
  env.jumpTo(274);
  assert.deepEqual(positions, [[5,4]]);
  assert.equal(env.next().due, 300);
  env.jumpTo(303);
  assert.deepEqual(positions, [[5,4],[0,4]]);
  assert.equal(env.next().due, 350);
  env.jumpTo(350);
  assert.deepEqual(positions.at(-1), [1,1]);
  stop();
  env.checkIdle();
});

test("visibility pauses immediately, discards catch-up and resumes only by a new play", () => {
  const env = environment(), positions = [];
  let pauses = 0;
  const stop = playTimeline([0,2,5], 1, tick => positions.push(tick), () => {pauses++;}, env);
  assert.deepEqual(positions, []);
  const cancelled = env.next().run;
  env.visibility(true);
  assert.equal(pauses, 1);
  env.checkIdle();
  env.jumpTo(100_000);
  env.visibility(false);
  cancelled(); // A callback already enqueued by the browser must do nothing after cleanup.
  assert.deepEqual(positions, []);
  env.checkIdle();

  const resume = playTimeline([0,2,5], 1, tick => positions.push(tick), assert.fail, env);
  assert.equal(env.next().due, 100_050);
  env.jumpTo(100_050);
  assert.deepEqual(positions, [2]);
  stop();
  resume();
  env.checkIdle();
});

test("starting hidden never arms timers; rapid timeline changes discard old callbacks", () => {
  const env = environment(), calls = [];
  let pauseCount = 0;
  env.visibility(true);
  playTimeline([0,1,2], 0, assert.fail, () => {pauseCount++;}, env);
  assert.equal(pauseCount, 1);
  env.checkIdle();
  env.visibility(false);
  const stopOld = playTimeline([0,1,2], 0, () => calls.push("obsolete"), assert.fail, env);
  const obsolete = env.next().run;
  stopOld();
  const stopFresh = playTimeline([0,2,5], 4, tick => calls.push(tick), assert.fail, env);
  obsolete();
  assert.equal(env.next().due, 50);
  env.jumpTo(50);
  assert.deepEqual(calls, [0]);
  assert.equal(env.next().due, 150);
  stopFresh();
  env.checkIdle();
});

test("long legal steps reuse one bounded timer instead of overflowing a browser timeout", () => {
  const env = environment(), positions = [];
  const stop = playTimeline([0,2147483647,2147483648], 0, tick => positions.push(tick), assert.fail, env);
  assert.equal(env.next().due, 2147483647);
  env.jumpTo(2147483647);
  assert.deepEqual(positions, [42949672]);
  assert.equal(env.next().due, 4294967294);
  stop();
  env.checkIdle();
});
