import { test } from "node:test";
import assert from "node:assert/strict";
import { editDraft, newImage, stepDraft, transform, validSize } from "../src/precision.ts";

test("new RGBA8 image is bounded and exact, including fully transparent RGB", () => {
  assert.equal(validSize(8192, 128), true);
  for (const dim of [[8192,129],[0,16],[8193,1],[1.5,16]]) assert.equal(validSize(...dim),false);
  assert.deepEqual(newImage(1, 2, [112,96,80,0]).doc.rgba, [112,96,80,0,112,96,80,0]);
});

test("overlapping move uses literal RGBA, preserves hidden RGB and is one undo/redo", () => {
  const frame={x:0,y:0,width:16,height:16};
  const rgba=[[16,32,48,128],[112,96,80,0],[0,255,0,255],[0,0,255,255]];
  const draft=editDraft(newImage(16,16,[0,0,0,0]), rgba.map((rgba,i)=>({x:i+2,y:3,rgba})));
  const r=transform(draft.doc,frame,{x:2,y:3,width:3,height:1},{x:3,y:3},"none",false,false);
  assert.equal(r.error,"");
  assert.deepEqual(draft.doc.rgba.slice(200,216),rgba.flat());
  const result=editDraft(draft,r.edits);
  assert.deepEqual(result.doc.rgba.slice(200,216),[[0,0,0,0],...rgba.slice(0,3)].flat());
  const restored=stepDraft(result,false);
  assert.deepEqual(restored.doc.rgba,draft.doc.rgba);
  assert.deepEqual(stepDraft(restored,true).doc.rgba,result.doc.rgba);
});

test("non-square rotation, flip and opt-in crop stay bounded by selected physical frame",()=>{
  const frame={x:0,y:2,width:3,height:2}, src={x:0,y:2,width:2,height:1};
  const draft=editDraft(newImage(3,6,[0,0,0,0]),[{x:1,y:2,rgba:[10,30,50,90]}]);
  const r=transform(draft.doc,frame,src,{x:2,y:2},"clockwise",true,false);
  assert.deepEqual(r.edits,[{x:2,y:3,rgba:[10,30,50,90]}]);
  const flip=transform(draft.doc,frame,src,{x:0,y:2},"horizontal",false,false);
  assert.deepEqual(flip.edits,[{x:0,y:2,rgba:[10,30,50,90]},{x:1,y:2,rgba:[0,0,0,0]}]);
  assert.match(transform(draft.doc,frame,src,{x:2,y:2},"none",true,false).error,/越界/);
  assert.match(transform(draft.doc,frame,src,{x:2,y:4},"clockwise",true,true).error,/之外/);
  assert.deepEqual(transform(draft.doc,frame,src,{x:2,y:2},"horizontal",true,true).edits,[{x:2,y:2,rgba:[10,30,50,90]}]);
});

test("large operation rejected before edits, standard 128 preset fits",()=>{
  for (const n of [128,256]) {
    const {doc}=newImage(n+1,n,[0,0,0,255]);
    for(let y=0;y<n;y++) for(let x=0;x<=n;x++) doc.rgba[(y*(n+1)+x)*4]=x%2*255;
    const r=transform(doc,{x:0,y:0,width:n+1,height:n},{x:0,y:0,width:n,height:n},{x:1,y:0},"none",false,false);
    if(n===256) { assert.match(r.error,/65,536/);assert.equal(r.edits.length,0); }
    else assert.equal(r.edits.length,128*129);
  }
});
