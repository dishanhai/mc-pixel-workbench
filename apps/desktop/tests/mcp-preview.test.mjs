import assert from "node:assert/strict";
import test from "node:test";
import { candidateFrames, candidatePreview, matchesCandidate, receiptDetail, receiptLabel, sourceForEdit } from "../src/mcp-preview.ts";

test("MCP preview cannot change the saved or editable document", () => {
  const doc = { width: 1, height: 2, rgba: [1,2,3,4,5,6,7,8], revision: 12, writable: true };
  const candidate = candidatePreview(doc, [{x:0,y:1,rgba:[41,42,43,44]}]);
  assert.deepEqual(doc.rgba, [1,2,3,4,5,6,7,8]);
  assert.deepEqual(candidate.rgba, [1,2,3,4,41,42,43,44]);
  assert.equal(candidate.revision, 12);
  assert.equal(candidate.writable, false);
  assert.equal(candidate.canUndo, false);
});

test("physical source frame is independent of play order, repeated stages and unplayed tiles", () => {
  const animation = {frameWidth:2,frameHeight:2,frames:[{index:3},{index:0},{index:3},{index:1}]};
  const doc = {width:4,height:6,animation};
  assert.equal(sourceForEdit(doc,{x:0,y:3}),2);
  assert.equal(sourceForEdit(doc,{x:2,y:3}),3);
  assert.equal(sourceForEdit(doc,{x:3,y:5}),5);
  assert.equal(sourceForEdit(doc,{x:4,y:0}),null);
});

test("frame choices and exact physical frame bounds include edits beyond the 16 displayed samples", () => {
  const doc = {width:16,height:16,animation:{frameWidth:8,frameHeight:8,frames:[{index:0}]}};
  const edits = Array.from({length:17},(_,i) => ({x:i%8,y:Math.floor(i/8),rgba:[1,0,0,255]}));
  edits.push({x:1,y:10,rgba:[1,0,0,255]},{x:6,y:15,rgba:[1,0,0,255]},{x:9,y:12,rgba:[1,0,0,255]});
  assert.deepEqual(candidateFrames(doc,edits),[
    {frame:0,changed:17,bounds:{x:0,y:0,width:8,height:3}},
    {frame:2,changed:2,bounds:{x:1,y:10,width:6,height:6}},
    {frame:3,changed:1,bounds:{x:9,y:12,width:1,height:1}},
  ]);
  assert.equal(candidateFrames({...doc,animation:null},edits)[0].frame,-1);
});

test("preview requires exact asset, base revision and pending receipt", () => {
  const doc={assetId:"textures/ore.png",revision:12};
  const proposal={assetId:doc.assetId,baseRevision:12,state:"proposal"};
  assert.equal(matchesCandidate(doc,proposal),true);
  assert.equal(matchesCandidate(doc,{...proposal,state:"draft"}),false);
  assert.equal(matchesCandidate({...doc,revision:13},proposal),false);
  assert.equal(matchesCandidate({...doc,assetId:"other.png"},proposal),false);
});

test("probe, actual read, adoption and a later save each retain distinct meaning", () => {
  assert.match(receiptDetail({kind:"probe"}),/未读取材质/);
  assert.equal(receiptLabel({kind:"inspect"}),"读取材质");
  assert.match(receiptDetail({kind:"inspect",revision:3}),/r3/);
  assert.match(receiptDetail({kind:"adopt",revision:4}),/未保存/);
  assert.match(receiptDetail({kind:"source_save",revision:6,savedExact:false}),/不等同于原样保存/);
  assert.match(receiptDetail({kind:"source_save",revision:4,savedExact:true}),/明确保存采纳版本 r4/);
  assert.match(receiptDetail({kind:"source_save",revision:6,savedExact:null}),/未确认/);
});
