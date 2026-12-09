import assert from "node:assert/strict";
import test from "node:test";
import { candidatePreview, stepForEdit } from "../src/mcp-preview.ts";

test("MCP preview cannot change the saved or editable document", () => {
  const doc = { width: 1, height: 2, rgba: [1,2,3,4,5,6,7,8], revision: 12, writable: true };
  const candidate = candidatePreview(doc, [{x:0,y:1,rgba:[41,42,43,44]}]);
  assert.deepEqual(doc.rgba, [1,2,3,4,5,6,7,8]);
  assert.deepEqual(candidate.rgba, [1,2,3,4,41,42,43,44]);
  assert.equal(candidate.revision, 12);
  assert.equal(candidate.writable, false);
  assert.equal(candidate.canUndo, false);
});

test("opening a candidate selects its source frame, rather than treating a playback step as a pixel offset", () => {
  const animation = { frameWidth: 16, frameHeight: 16, frames: [{index:0},{index:2},{index:2}] };
  assert.equal(stepForEdit({width:16,animation},{x:8,y:33}), 1);
  assert.equal(stepForEdit({width:16,animation},{x:8,y:17}), -1);
});
