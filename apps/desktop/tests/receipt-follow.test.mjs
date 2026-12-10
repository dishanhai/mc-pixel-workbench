import assert from "node:assert/strict";
import test from "node:test";
import { EMPTY_RECEIPTS,receiveReceipts,toggleReceiptFollow } from "../src/mcp-preview.ts";

const window = (last,count,sessionId="current") => Array.from({length:count},(_,i) => ({
  sessionId,sequence:last-i,kind:"inspect",actor:"mcp",assetId:"a.png",proposalId:null,
  revision:1,baseRevision:null,savedExact:null,
}));

test("frozen activity and pinned evidence stay fixed while actual receipts still accumulate", () => {
  let view=receiveReceipts(EMPTY_RECEIPTS,window(10,10));
  view={...view,pinned:view.latest[3]};
  view=toggleReceiptFollow(view);
  const frozen=view.frozen;
  view=receiveReceipts(view,window(50,32));
  assert.equal(view.latest[0].sequence,50);
  assert.equal(view.frozen,frozen);
  assert.equal(view.frozen[0].sequence,10);
  assert.equal(view.pinned.sequence,7);
  assert.equal(view.omitted,0);
  view=toggleReceiptFollow(view);
  assert.equal(view.frozen,null);
  assert.equal(view.omitted,8);
  assert.equal(view.pinned.sequence,7);
});

test("retained pending receipts are not reported as lost and ordinary reconnect can reveal a real gap", () => {
  let view=receiveReceipts(EMPTY_RECEIPTS,window(1,1));
  view=toggleReceiptFollow(view);
  view=receiveReceipts(view,window(33,32));
  view=toggleReceiptFollow(view);
  assert.equal(view.omitted,0);
  view=receiveReceipts(view,window(70,32));
  assert.equal(view.omitted,5);
  assert.equal(receiveReceipts(view,window(50,32)),view);
});

test("a fresh or closed session cannot inherit pause, selected evidence, or missed counts", () => {
  let view=receiveReceipts(EMPTY_RECEIPTS,window(34,32));
  assert.equal(view.omitted,0); // Opening a dock with already-truncated history is not missing newly followed events.
  view=toggleReceiptFollow({...view,pinned:view.latest[0],omitted:7});
  const next=receiveReceipts(view,window(4,4,"fresh"));
  assert.equal(next.frozen,null);
  assert.equal(next.pinned,null);
  assert.equal(next.omitted,0);
  assert.equal(receiveReceipts(view,[]),EMPTY_RECEIPTS);
});
