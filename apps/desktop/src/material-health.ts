import type { Failure, Region, Snapshot } from "./api.ts";
import { sourceRegion } from "./timeline-clock.ts";
import { contains } from "./precision.ts";

export type HealthScope = "selected" | "changed" | "pre-export";
export type HealthDraft = { width: number; height: number; rgba: number[] };
export type HealthRequest =
  | { scope: "changed"; draft?: HealthDraft }
  | { scope: "selected" | "pre-export"; assetId: string; expectedRevision: number; frame?: number };

export type HealthAsset = { assetId: string; revision: number | null; sourceFrame: number | null; roi: Region | null };
export type HealthFinding = {
  ruleId: string;
  severity: string;
  certainty: string;
  message: string;
  assets: HealthAsset[];
  evidence: unknown;
};
export const NEW_HEALTH_ASSET = "<new PNG draft>";
export type HealthItem = {
  assetId: string;
  revision: number | null;
  state: "checked" | "unreadable";
  findings: HealthFinding[];
  error: Failure | null;
  candidate: { pngBytes: number; metadataBytes: number | null } | null;
  comparisons?: { scope: "siblings" | "changed" | "not-run"; checked: number; unreadable: number; truncated: number };
};
export type HealthStart = { runId: number; scope: HealthScope; total: number; truncated: number };
export type HealthProgress = {
  status: "running" | "paused" | "cancelled" | "done";
  checked: number; unreadable: number; total: number; truncated: number;
  item: HealthItem | null;
};

export const scopeNames: Record<HealthScope, string> = {
  selected: "当前图块", changed: "已改草稿", "pre-export": "导出前",
};

export function pendingCount(report: HealthProgress) {
  return Math.max(0, report.total - report.checked - report.unreadable);
}

export function healthRequest(scope: HealthScope,
  doc: { assetId: string; revision: number } | null, frame: number, draft?: HealthDraft): HealthRequest | null {
  if (scope === "changed") return draft ? { scope, draft } : { scope };
  if (!doc) return null;
  return { scope, assetId: doc.assetId, expectedRevision: doc.revision, ...(frame >= 0 ? { frame } : {}) };
}

export function locateHealthAsset(target: HealthAsset, doc: Snapshot, unsaved: boolean) {
  if (target.assetId !== (unsaved ? NEW_HEALTH_ASSET : doc.assetId)
    || !unsaved && (target.revision === null || target.revision !== doc.revision)) return null;
  const frame = target.sourceFrame === 0 && !doc.animation ? -1 : target.sourceFrame ?? -1;
  if (frame >= 0) {
    const animation = doc.animation;
    if (!animation || !Number.isSafeInteger(frame) || frame >=
      Math.floor(doc.width / animation.frameWidth) * Math.floor(doc.height / animation.frameHeight)) return null;
  }
  const view = sourceRegion(doc.width,doc.height,doc.animation,frame);
  return { frame, bounds: target.roi && contains(view,target.roi) ? target.roi : null };
}
export function findingMessage(finding: HealthFinding) {
  switch (finding.ruleId) {
    case "grid.non_power_of_two": return "方块或物品的图块尺寸不是 2 的幂；检查像素密度与 mipmap 设置，不一定是错误。";
    case "grid.suspect_mixed_2x": return "多数区域对齐 2×2 像素格，此处不同；确认这是否是刻意保留的细节。";
    case "duplicate.png_bytes": return "PNG 字节相同；复用前仍须确认引用和动画。";
    case "duplicate.visible_texels": return "可见像素相同；这不表示透明像素、引用或动画时序相同。";
    case "audit.duplicates_truncated": return "重复项只展示限额内的结果。可缩小范围后复查。";
    default: return finding.message;
  }
}