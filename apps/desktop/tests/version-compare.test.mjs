import test from "node:test";
import assert from "node:assert/strict";
import { canSaveVersion, frameCount, physicalRegion, rasterViewport, sharedViewport, visibleMarker } from "../src/version-compare.ts";

test("versions compare physical frames on multiple columns, independently of playback", () => {
  const sheet = {width:6,height:8,frameWidth:3,frameHeight:2};
  assert.deepEqual(physicalRegion(sheet,3),{x:3,y:2,width:3,height:2});
  assert.deepEqual(physicalRegion(sheet,6),{x:0,y:6,width:3,height:2});
  assert.equal(physicalRegion(sheet,8),null);
  assert.equal(physicalRegion(null,0),null);
  assert.equal(frameCount([sheet,{width:8,height:8,frameWidth:null,frameHeight:null},null]),8);
});

test("preview uses one shared extent and zoom anchor with gaps for missing sides", () => {
  const a={x:8,y:8,width:8,height:6}, b={x:0,y:0,width:4,height:4};
  assert.deepEqual(sharedViewport([a,b,null],1,null),{x:0,y:0,width:8,height:6});
  assert.deepEqual(sharedViewport([a,b,null],2,{x:7,y:5}),{x:4,y:3,width:4,height:3});
  assert.deepEqual(sharedViewport([a,b,null],8,{x:0,y:0}),{x:0,y:0,width:1,height:1});
});
test("conflicts mark exact physical frame coordinates and do not appear on another frame", () => {
  const p={x:8,y:13,sourceFrame:4,frameX:3,frameY:6};
  assert.deepEqual(visibleMarker(p,4,{x:2,y:4,width:4,height:4}),{x:1,y:2});
  assert.equal(visibleMarker(p,5,{x:2,y:4,width:4,height:4}),null);
  assert.deepEqual(visibleMarker(p,-1,{x:7,y:12,width:3,height:3}),{x:1,y:1});
});

test("save requires eligible Git candidate; conflict and two-copy modes cannot save", () => {
  const result={mode:"git",comparisonId:"id",comparison:{status:"mergeable",hasCandidate:true}};
  assert.equal(canSaveVersion(result),true);
  assert.equal(canSaveVersion({...result,mode:"copies"}),false);
  assert.equal(canSaveVersion({...result,comparisonId:null}),false);
  assert.equal(canSaveVersion({...result,comparison:{status:"conflict",hasCandidate:true}}),false);
});


test("wide and tall inputs cannot allocate a viewport raster at their Cartesian product", () => {
  const wide={x:0,y:0,width:8192,height:8}, tall={x:0,y:0,width:8,height:8192};
  const view = sharedViewport([wide,tall],1,null);
  assert.deepEqual(rasterViewport(view),{width:256,height:256});
  assert.deepEqual(rasterViewport(wide),{width:256,height:1});
  assert.deepEqual(rasterViewport({x:0,y:0,width:16,height:32}),{width:16,height:32});
});