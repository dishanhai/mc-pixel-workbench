import test from "node:test";
import assert from "node:assert/strict";
import { healthRequest, locateHealthAsset, NEW_HEALTH_ASSET, pendingCount } from "../src/material-health.ts";

const doc = { assetId:"textures/block/ore.png", revision:5, width:32, height:32, animation:{
  frameWidth:16, frameHeight:16, frames:[{index:0,time:2}], interpolate:false,
}};
const location = { assetId:doc.assetId, revision:5, sourceFrame:3, roi:{x:18,y:21,width:2,height:2} };

test("material-health scope uses chosen physical frame, exact export intent and explicit unsaved input", () => {
  assert.deepEqual(healthRequest("selected",doc,3),{scope:"selected",assetId:doc.assetId,expectedRevision:5,frame:3});
  assert.deepEqual(healthRequest("pre-export",doc,-1),{scope:"pre-export",assetId:doc.assetId,expectedRevision:5});
  assert.equal(healthRequest("selected",null,0),null);
  const draft = {width:1,height:1,rgba:[255,0,0,91]};
  assert.deepEqual(healthRequest("changed",null,-1,draft),{scope:"changed",draft});
  assert.deepEqual(healthRequest("changed",doc,3),{scope:"changed"});
});

test("only matching evidence can focus a physical source frame, including an unplayed slot", () => {
  assert.deepEqual(locateHealthAsset(location,doc,false),{frame:3,bounds:location.roi});
  assert.equal(locateHealthAsset({...location,revision:4},doc,false),null);
  assert.equal(locateHealthAsset({...location,revision:null},doc,false),null);
  assert.equal(locateHealthAsset({...location,sourceFrame:4},doc,false),null);
  assert.deepEqual(locateHealthAsset({...location,roi:{x:1,y:2,width:2,height:2}},doc,false),{frame:3,bounds:null});
});

test("static frame zero remains a valid full-source finding; standalone uses a unique synthetic source", () => {
  const staticDoc = {...doc,animation:null};
  assert.deepEqual(locateHealthAsset({...location,sourceFrame:0},staticDoc,false),{frame:-1,bounds:location.roi});
  assert.equal(locateHealthAsset(location,staticDoc,false),null);
  assert.deepEqual(locateHealthAsset({...location,assetId:NEW_HEALTH_ASSET,revision:null,sourceFrame:0},
    staticDoc,true),{frame:-1,bounds:location.roi});
});

test("pending excludes checked and unreadable only; omitted entries are reported separately", () => {
  assert.equal(pendingCount({status:"paused",checked:3,unreadable:2,total:6,truncated:8,item:null}),1);
  assert.equal(pendingCount({status:"done",checked:4,unreadable:1,total:5,truncated:12,item:null}),0);
});
