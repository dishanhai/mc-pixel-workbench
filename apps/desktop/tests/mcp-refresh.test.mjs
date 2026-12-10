import test from "node:test";
import assert from "node:assert/strict";
import { createMcpRefresh } from "../src/mcp-refresh.ts";

function fixture() {
  const reads = [], accepted = [], failures = [];
  const queue = createMcpRefresh(
    () => new Promise((resolve, reject) => reads.push({ resolve, reject })),
    value => accepted.push(value),
    failure => failures.push(failure),
  );
  return { reads, accepted, failures, queue };
}
const drain = async () => { await Promise.resolve(); await Promise.resolve(); };

test("100 receipt invalidations during a read cause only one trailing read", async () => {
  const { queue, reads, accepted } = fixture();
  queue.setVisible(true);
  for (let i = 0; i < 100; i++) queue.invalidate();
  assert.equal(reads.length, 1);
  reads[0].resolve("first");
  await drain();
  assert.equal(reads.length, 2);
  reads[1].resolve("latest");
  await drain();
  assert.deepEqual(accepted, ["first", "latest"]);
  assert.equal(reads.length, 2);
});

test("the hidden sink neither reads nor applies a reply; reopening reads once", async () => {
  const { queue, reads, accepted } = fixture();
  queue.invalidate();
  assert.equal(reads.length, 0);
  queue.setVisible(true);
  queue.setVisible(false);
  for (let i = 0; i < 100; i++) queue.invalidate();
  reads[0].resolve("hidden");
  await drain();
  assert.equal(reads.length, 1);
  assert.deepEqual(accepted, []);
  queue.setVisible(true);
  assert.equal(reads.length, 2);
  reads[1].resolve("resumed");
  await drain();
  assert.deepEqual(accepted, ["resumed"]);
});

test("workspace reset discards old data and still never overlaps reads", async () => {
  const { queue, reads, failures, accepted } = fixture();
  queue.setVisible(true);
  queue.reset();
  assert.equal(reads.length, 1);
  reads[0].reject("old workspace failure");
  await drain();
  assert.deepEqual(failures, []);
  assert.equal(reads.length, 2);
  reads[1].resolve("new workspace");
  await drain();
  assert.deepEqual(accepted, ["new workspace"]);
});

test("a failure is reported without polling and disposal discards a late reply", async () => {
  const { queue, reads, failures, accepted } = fixture();
  queue.setVisible(true);
  reads[0].reject("failed");
  await drain();
  assert.deepEqual(failures, ["failed"]);
  assert.equal(reads.length, 1);
  queue.invalidate();
  assert.equal(reads.length, 2);
  queue.dispose();
  queue.invalidate();
  reads[1].resolve("late");
  await drain();
  assert.deepEqual(accepted, []);
  assert.equal(reads.length, 2);
});
