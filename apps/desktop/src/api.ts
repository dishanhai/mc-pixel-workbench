import { invoke, isTauri } from "@tauri-apps/api/core";

export type RGBA = [number, number, number, number];
export type Point = { x: number; y: number };
export type Region = Point & { width: number; height: number };
export type PixelEdit = Point & { rgba: RGBA };
export type Animation = {
  frameWidth: number;
  frameHeight: number;
  frames: { index: number; time: number }[];
  interpolate: boolean;
};
export type Snapshot = {
  assetId: string;
  revision: number;
  width: number;
  height: number;
  rgba: number[];
  writable: boolean;
  alphaWritable: boolean;
  readOnlyReason: string | null;
  dirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  animation: Animation | null;
  animationError: string | null;
};
export type Project = { name: string; assets: { assetId: string; sizeBytes: number }[] };
export type Diff = {
  assetId: string;
  revision: number;
  changedPixels: number;
  visibleChangedPixels: number;
  bounds: Region | null;
};
export type Failure = { code: string; message: string };

export const native = isTauri();
export function normalizeFailure(value: unknown): Failure {
  if (value && typeof value === "object" && "message" in value) {
    const code = "code" in value ? String(value.code) : "DESKTOP_ERROR";
    return { code, message: String(value.message) };
  }
  return { code: "DESKTOP_ERROR", message: String(value) };
}

const args = ({ assetId, revision }: Snapshot) => ({ assetId, expectedRevision: revision });

export const api = {
  pickWorkspace: () => invoke<Project | null>("pick_workspace"),
  pickTexture: () => invoke<{ project: Project; snapshot: Snapshot } | null>("pick_texture"),
  closeWorkspace: () => invoke<void>("close_workspace"),
  open: (assetId: string) => invoke<Snapshot>("open_texture", { assetId }),
  edit: (doc: Snapshot, edits: PixelEdit[]) => invoke<Snapshot>("edit_texture", { ...args(doc), edits }),
  undo: (doc: Snapshot) => invoke<Snapshot>("undo_texture", args(doc)),
  redo: (doc: Snapshot) => invoke<Snapshot>("redo_texture", args(doc)),
  reload: (doc: Snapshot) => invoke<Snapshot>("reload_texture", args(doc)),
  save: (doc: Snapshot) => invoke<Snapshot>("save_texture", args(doc)),
  diff: (assetId: string) => invoke<Diff>("diff_texture", { assetId }),
};
