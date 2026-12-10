import test from "node:test";
import assert from "node:assert/strict";
import { hitSeam, readSeam, seams, sourcePixel } from "../src/connected.ts";

function sheet(assetId,n,tag) {
  const rgba=[];
  for(let y=0;y<n;y++) for(let x=0;x<n;x++) rgba.push(x,y,tag,255);
  return {assetId,width:n,height:n,revision:0,rgba};
}
const quad=(source,x,y)=>({source,x,y});
const full=[quad("atlas",0,0),quad("atlas",8,0),quad("atlas",0,8),quad("atlas",8,8)];
const plain=full.map(q=>({...q,source:"base"}));
const grid={format:"ldlib.connection",pattern:"wall",base:sheet("base.png",16,1),atlas:sheet("atlas.png",32,2),
  tileSize:16,cells:Array(9).fill(full)};
test("a shared edge samples both source sheets in integer texture coordinates",()=>{
  const edges=seams(grid);assert.equal(edges.length,12);
  const hit=hitSeam(grid,edges,32,20.5);assert.deepEqual(edges[hit.index],{axis:"right",cell:4});
  assert.deepEqual(readSeam(grid,edges[hit.index],hit.offset),[
    {assetId:"atlas.png",x:15,y:4,rgba:[15,4,2,255]},
    {assetId:"atlas.png",x:0,y:4,rgba:[0,4,2,255]}]);
  const down=hitSeam(grid,edges,20.5,32); assert.deepEqual(edges[down.index],{axis:"down",cell:4});
  assert.deepEqual(readSeam(grid,edges[down.index],down.offset).map(p=>[p.x,p.y]),[[4,15],[4,0]]);
});
test("missing cells and clicks away from shared edges have no seam; isolated tile uses base",()=>{
  const v={...grid,cells:[plain,null,null,null,null,null,null,null,null]};
  assert.deepEqual(seams(v),[]);assert.equal(hitSeam(v,[],16,4),null);
  assert.equal(sourcePixel(v,1,0,0),null);
  const pixel=sourcePixel(v,0,15,12);assert.equal(pixel.sheet.assetId,"base.png");assert.deepEqual([pixel.x,pixel.y],[15,12]);
  assert.equal(hitSeam(grid,seams(grid),8,8),null);assert.equal(hitSeam(grid,seams(grid),48,4),null);
});
test("quadrants scale to other supported even square tiles without hardcoded 16px offsets",()=>{
  const v={...grid,tileSize:4,atlas:sheet("atlas.png",8,2),cells:Array(9).fill([
    quad("atlas",0,0),quad("atlas",2,0),quad("atlas",0,2),quad("atlas",2,2)])};
  assert.deepEqual(readSeam(v,{cell:4,axis:"right"},1).map(p=>p.rgba),[[3,1,2,255],[0,1,2,255]]);
});
