import type { Failure, Snapshot } from "./api.ts";

type Source = Pick<Snapshot,"assetId"|"revision"|"dirty"|"timeline">;
export type DiskConflict = { sessionId: number; assetId: string; revision: number; cause: Failure };

export function detectedDiskConflict(cause: Failure, sessionId: number | undefined, source?: Source): DiskConflict | null {
  return cause.code === "EXTERNAL_CHANGE" && sessionId !== undefined && source
    ? { sessionId, assetId: source.assetId, revision: source.revision, cause } : null;
}

export function currentDiskConflict(conflict: DiskConflict | null, sessionId: number | undefined, source: Source | null) {
  return conflict && source && conflict.sessionId === sessionId && conflict.assetId === source.assetId
    && conflict.revision === source.revision ? conflict : null;
}

export function hasRescuableDraft(source: Source | null, conflict: DiskConflict | null) {
  return Boolean(source && conflict && (source.dirty || source.timeline?.dirty));
}
