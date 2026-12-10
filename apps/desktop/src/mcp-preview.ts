import type { McpActivity, PixelEdit, Proposal, Region, Snapshot } from "./api.ts";

export function candidatePreview(doc: Snapshot, edits: PixelEdit[]): Snapshot {
  const rgba = doc.rgba.slice();
  for (const edit of edits) {
    if (!validPoint(doc,edit)) continue;
    const offset = (edit.y * doc.width + edit.x) * 4;
    for (let channel = 0; channel < 4; channel++) rgba[offset + channel] = edit.rgba[channel];
  }
  return { ...doc, rgba, writable: false, alphaWritable: false, canUndo: false, canRedo: false };
}

const validPoint = (doc: Pick<Snapshot,"width"|"height">, edit: {x:number;y:number}) =>
  Number.isInteger(edit.x) && Number.isInteger(edit.y) && edit.x >= 0 && edit.x < doc.width && edit.y >= 0 && edit.y < doc.height;

export function sourceForEdit(doc: Pick<Snapshot,"width"|"height"|"animation">, edit: {x:number;y:number}): number | null {
  if (!validPoint(doc,edit)) return null;
  const a = doc.animation;
  if (!a) return -1;
  const columns = Math.floor(doc.width / a.frameWidth);
  return Math.floor(edit.y / a.frameHeight) * columns + Math.floor(edit.x / a.frameWidth);
}

export type CandidateFrame = { frame: number; changed: number; bounds: Region };

export function candidateFrames(doc: Pick<Snapshot,"width"|"height"|"animation">, edits: PixelEdit[]): CandidateFrame[] {
  const frames = new Map<number,CandidateFrame>();
  for (const edit of edits) {
    const frame = sourceForEdit(doc,edit);
    if (frame === null) continue;
    const current = frames.get(frame);
    if (!current) {
      frames.set(frame,{ frame, changed: 1, bounds: {x:edit.x,y:edit.y,width:1,height:1} });
      continue;
    }
    current.changed += 1;
    const x = Math.min(current.bounds.x,edit.x), y = Math.min(current.bounds.y,edit.y);
    current.bounds = {x,y,width:Math.max(current.bounds.x + current.bounds.width,edit.x + 1) - x,
      height:Math.max(current.bounds.y + current.bounds.height,edit.y + 1) - y};
  }
  return [...frames.values()].sort((a,b) => a.frame - b.frame);
}

export function matchesCandidate(doc: Snapshot | null, proposal: Proposal | null | undefined) {
  return Boolean(doc && proposal?.state === "proposal" && doc.assetId === proposal.assetId && doc.revision === proposal.baseRevision);
}

const acts: Record<McpActivity["kind"],string> = {
  probe: "连接探测",
  list: "列出材质",
  inspect: "读取材质",
  audit: "审计材质",
  propose: "提交候选",
  status: "查询候选状态",
  adopt: "采纳到草稿",
  reject: "拒绝候选",
  source_save: "保存源文件",
};

export function receiptLabel(activity: McpActivity) {
  return acts[activity.kind];
}

export function receiptDetail(activity: McpActivity) {
  const rev = activity.revision === null ? "" : " r" + activity.revision;
  switch (activity.kind) {
    case "probe": return "仅确认联动可达，未读取材质。";
    case "list": return "只返回材质列表，不表示读取了图像像素。";
    case "inspect": return activity.revision === null ? "读取磁盘快照；无打开版本回执。" : "已读取版本" + rev + "。";
    case "audit": return "已完成本次审计请求；范围不等于整包验收。";
    case "propose": return "候选已登记，未采纳、未写入源文件。";
    case "status": return "仅查询状态；没有采纳或保存。";
    case "adopt": return "进入草稿" + rev + "，未保存。";
    case "reject": return "候选已拒绝，不写入源文件。";
    case "source_save":
      return activity.savedExact === true ? "已明确保存采纳版本" + rev + "。"
        : activity.savedExact === false ? "已保存后续版本" + rev + "，不等同于原样保存此候选。"
          : "已保存源文件" + rev + "，与采纳版本是否一致未确认。";
  }
}

export type ReceiptView = {
  latest: McpActivity[];
  frozen: McpActivity[] | null;
  pinned: McpActivity | null;
  omitted: number;
};

export const EMPTY_RECEIPTS: ReceiptView = { latest: [], frozen: null, pinned: null, omitted: 0 };

function missedBetween(previous: McpActivity[], current: McpActivity[]) {
  if (!previous.length || !current.length || previous[0].sessionId !== current[0].sessionId) return 0;
  return Math.max(0,current[current.length - 1].sequence - previous[0].sequence - 1);
}

export function receiveReceipts(view: ReceiptView, current: McpActivity[]) {
  if (!current.length) return EMPTY_RECEIPTS;
  const head = current[0], last = view.latest[0];
  if (!last || head.sessionId !== last.sessionId) return { ...EMPTY_RECEIPTS, latest: current };
  if (head.sequence <= last.sequence) return view;
  const omitted = view.frozen ? view.omitted : missedBetween(view.latest,current) || view.omitted;
  return { ...view, latest: current, omitted };
}

export function toggleReceiptFollow(view: ReceiptView) {
  if (!view.latest.length) return view;
  if (!view.frozen) return { ...view, frozen: view.latest, omitted: 0 };
  return { ...view, frozen: null, omitted: missedBetween(view.frozen,view.latest) };
}
