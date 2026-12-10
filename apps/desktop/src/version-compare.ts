import type { Point, Region } from "./api.ts";

export type VersionSheet = {
  width: number;
  height: number;
  rgba: number[];
  exactRgba: boolean;
  readOnlyReason: string | null;
  sidecarBytes: number | null;
  frameWidth: number | null;
  frameHeight: number | null;
};
export type VersionConflict = { x: number; y: number; sourceFrame: number | null; frameX: number; frameY: number };
export type VersionCompare = {
  comparisonId: string | null;
  mode: "git" | "copies";
  refs: { base: string | null; ours: string | null; theirs: string | null };
  comparison: {
    status: "identical" | "one-sided" | "mergeable" | "conflict" | "two-way";
    reason: string;
    base: VersionSheet | null;
    ours: VersionSheet | null;
    theirs: VersionSheet | null;
    conflictCount: number;
    conflicts: VersionConflict[];
    hasCandidate: boolean;
  };
};

export const versionStatus: Record<VersionCompare["comparison"]["status"],string> = {
  identical: "两侧相同", "one-sided": "仅一侧变更", mergeable: "可合并候选",
  conflict: "存在冲突", "two-way": "仅双向对照",
};

export function physicalRegion(sheet: VersionSheet | null, frame: number): Region | null {
  if (!sheet) return null;
  if (frame < 0) return { x:0,y:0,width:sheet.width,height:sheet.height };
  const { frameWidth: w, frameHeight: h } = sheet;
  if (!w || !h) return frame === 0 ? {x:0,y:0,width:sheet.width,height:sheet.height} : null;
  const cols = Math.floor(sheet.width / w);
  const rows = Math.floor(sheet.height / h);
  if (!Number.isSafeInteger(frame) || frame >= cols * rows) return null;
  return { x:frame % cols * w,y:Math.floor(frame / cols) * h,width:w,height:h };
}

export function frameCount(sheets: (VersionSheet | null)[]) {
  return Math.max(1,...sheets.map(s => s?.frameWidth && s.frameHeight
    ? Math.floor(s.width / s.frameWidth) * Math.floor(s.height / s.frameHeight) : 1));
}

export function sharedViewport(regions: (Region | null)[], zoom: number, anchor: Point | null): Region {
  const w = Math.max(1,...regions.map(r => r?.width ?? 0)), h = Math.max(1,...regions.map(r => r?.height ?? 0));
  const width = Math.max(1,Math.ceil(w / zoom)), height = Math.max(1,Math.ceil(h / zoom));
  const x = Math.min(w - width,Math.max(0,Math.floor((anchor?.x ?? w / 2) - width / 2)));
  const y = Math.min(h - height,Math.max(0,Math.floor((anchor?.y ?? h / 2) - height / 2)));
  return {x,y,width,height};
}

export function rasterViewport(view: Region) {
  const ratio = Math.min(1,256 / Math.max(view.width,view.height));
  return {width:Math.max(1,Math.round(view.width * ratio)),height:Math.max(1,Math.round(view.height * ratio))};
}

export function visibleMarker(conflict: VersionConflict | null, frame: number, view: Region) {
  if (!conflict || frame >= 0 && frame !== (conflict.sourceFrame ?? 0)) return null;
  const x = (frame < 0 ? conflict.x : conflict.frameX) - view.x;
  const y = (frame < 0 ? conflict.y : conflict.frameY) - view.y;
  return x >= 0 && y >= 0 && x < view.width && y < view.height ? {x,y} : null;
}

export function canSaveVersion(result: VersionCompare | null) {
  return Boolean(result?.mode === "git" && result.comparisonId && result.comparison.hasCandidate
    && result.comparison.status !== "conflict" && result.comparison.status !== "two-way");
}
