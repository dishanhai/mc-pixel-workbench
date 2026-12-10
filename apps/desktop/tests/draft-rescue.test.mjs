import assert from "node:assert/strict";
import test from "node:test";
import { currentDiskConflict, detectedDiskConflict, hasRescuableDraft } from "../src/draft-rescue.ts";

const pixels = {assetId:"textures/a.png",revision:5,dirty:true,timeline:null};
const source = {...pixels,dirty:false};
const timing = {...source,timeline:{dirty:true}};
const external = {code:"EXTERNAL_CHANGE",message:"Verified on disk"};

test("external conflict is attached only to an explicitly known document and workspace", () => {
  assert.equal(detectedDiskConflict(external,7),null);
  assert.equal(detectedDiskConflict(external,undefined,pixels),null);
  assert.equal(detectedDiskConflict({...external,code:"STALE_REVISION"},7,pixels),null);
  const stamp = detectedDiskConflict(external,7,pixels);
  assert.equal(currentDiskConflict(stamp,7,pixels),stamp);
  assert.equal(currentDiskConflict(stamp,8,pixels),null);
  assert.equal(currentDiskConflict(stamp,7,{...pixels,assetId:"textures/b.png"}),null);
  assert.equal(currentDiskConflict(stamp,7,{...pixels,revision:6}),null);
});

test("either a PNG or timing-only draft is recoverable, but a clean buffer is not", () => {
  const stamp = detectedDiskConflict(external,7,pixels);
  assert.equal(hasRescuableDraft(pixels,currentDiskConflict(stamp,7,pixels)),true);
  assert.equal(hasRescuableDraft(timing,currentDiskConflict(stamp,7,timing)),true);
  assert.equal(hasRescuableDraft(source,currentDiskConflict(stamp,7,source)),false);
  assert.equal(hasRescuableDraft(pixels,null),false);
});
