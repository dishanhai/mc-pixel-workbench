import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Connected, Pattern } from "./connected.ts";
import type { VersionCompare } from "./version-compare.ts";
import type { HealthDraft, HealthProgress, HealthRequest, HealthStart } from "./material-health.ts";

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
export type Timeline = {
  saved: Animation;
  stepKeys: number[];
  overrides: (number | null)[];
  defaultTicks: number;
  dirty: boolean;
  canAppend: boolean;
};
export type TimelineAction =
  | { kind: "time"; step: number; ticks: number | null }
  | { kind: "move"; step: number; to: number }
  | { kind: "duplicate" | "remove"; step: number }
  | { kind: "insert"; at: number; source: number }
  | { kind: "reset" };
export type Snapshot = {
  assetId: string;
  revision: number;
  width: number;
  height: number;
  sourceBitDepth?: number;
  rgba: number[];
  writable: boolean;
  alphaWritable: boolean;
  readOnlyReason: string | null;
  dirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  animation: Animation | null;
  animationError: string | null;
  timeline?: Timeline | null;
};
export type Project = {
  name: string;
  assets: { assetId: string; sizeBytes: number }[];
  sessionId: number;
  projectPalette: boolean;
};
export type EditorOpen = { snapshot: Snapshot; externalChange?: boolean };
type OpenedTexture = EditorOpen & { project: Project };
type Transfer = {
  name: string;
  paired: boolean;
  opened: OpenedTexture | null;
  open_error: string | null;
};

export type PaletteScope = { kind: "frame"; frameIndex: number } | { kind: "source_sheet" };
export type PaletteColor = { rgba: string; count: number };
export type PaletteSummary = {
  scope: PaletteScope;
  totalPixels: number;
  transparentPixels: number;
  distinctVisibleColors: number;
  colors: PaletteColor[];
};
export type PaletteSwatch = { id: string; name?: string | null; rgba: string };
export type PaletteGroup = { id: string; name: string; swatches: PaletteSwatch[] };
export type ProjectPalette = { revision: string; schemaVersion: number; groups: PaletteGroup[] };
export type PaletteCommit = ProjectPalette & { groupId?: string; swatchId?: string };
export type PaletteAction =
  | { kind: "createGroup"; name: string }
  | { kind: "renameGroup"; groupId: string; name: string }
  | { kind: "reorderGroups"; ids: string[] }
  | { kind: "addSwatch"; groupId?: string; rgba: string; name?: string }
  | { kind: "reorderSwatches"; groupId: string; ids: string[] };
export type Diff = {
  assetId: string;
  revision: number;
  changedPixels: number;
  visibleChangedPixels: number;
  bounds: Region | null;
};
export type Failure = { code: string; message: string };
export type Proposal = {
  proposalId: string;
  assetId: string;
  baseRevision: number;
  revision: number | null;
  state: "proposal" | "draft" | "rejected" | "stale" | "saved";
  saved: boolean;
  diff: {
    changedPixels: number;
    visibleChangedPixels: number;
    bounds: Region;
    pixels: (Point & { before: RGBA; after: RGBA; visible: boolean })[];
    pixelsTruncated: boolean;
  };
};
export type McpActivity = {
  sessionId: string;
  sequence: number;
  kind: "probe" | "list" | "inspect" | "audit" | "propose" | "status" | "adopt" | "reject" | "source_save";
  actor: "mcp" | "user";
  assetId: string | null;
  proposalId: string | null;
  revision: number | null;
  baseRevision: number | null;
  savedExact: boolean | null;
};
export type McpState = { enabled: boolean; listening: boolean; seenCli: boolean; error: string | null; proposals: Proposal[]; activity: McpActivity[] };
export type ProposalDetail = { proposal: Proposal; edits: PixelEdit[] };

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
  connectedPreview: (sessionId:number, assetId:string, expectedRevision:number, pattern:Pattern) =>
    invoke<Connected>("connected_preview",{sessionId,assetId,expectedRevision,pattern}),
  healthStart: (sessionId: number, request: HealthRequest) =>
    invoke<HealthStart>("health_start", { sessionId, request }),
  healthStep: (sessionId: number, runId: number) =>
    invoke<HealthProgress>("health_step", { sessionId, runId }),
  healthControl: (sessionId: number, runId: number, action: "pause" | "resume" | "cancel", draft?: HealthDraft, expectedRevision?: number) =>
    invoke<HealthProgress>("health_control", { sessionId, runId, action, draft, expectedRevision }),
  versionRefs: (sessionId: number) => invoke<string[]>("version_refs", { sessionId }),
  versionCompare: (sessionId: number, assetId: string, ours: string, theirs: string) =>
    invoke<VersionCompare>("version_compare", { sessionId, assetId, ours, theirs }),
  versionCompareCopies: (sessionId: number) => invoke<VersionCompare | null>("version_compare_copies", { sessionId }),
  versionSaveCandidate: (sessionId: number, comparisonId: string) =>
    invoke<string | null>("version_save_candidate", { sessionId, comparisonId }),
  pickWorkspace: () => invoke<Project | null>("pick_workspace"),
  pickTexture: () => invoke<OpenedTexture | null>("pick_texture"),
  closeWorkspace: () => invoke<void>("close_workspace"),
  open: (assetId: string) => invoke<Snapshot>("open_texture", { assetId }),
  openForEditor: (sessionId: number, assetId: string) =>
    invoke<EditorOpen>("open_texture_for_editor", { sessionId, assetId }),
  edit: (doc: Snapshot, edits: PixelEdit[]) => invoke<Snapshot>("edit_texture", { ...args(doc), edits }),
  undo: (doc: Snapshot) => invoke<Snapshot>("undo_texture", args(doc)),
  redo: (doc: Snapshot) => invoke<Snapshot>("redo_texture", args(doc)),
  reload: (doc: Snapshot) => invoke<Snapshot>("reload_texture", args(doc)),
  importPng: () => invoke<Transfer | null>("import_png"),
  rescueTexture: (sessionId: number, doc: Snapshot) =>
    invoke<Transfer | null>("rescue_texture", { sessionId, ...args(doc) }),
  exportPng: (sessionId: number, doc: Snapshot, frame: number | null) =>
    invoke<Transfer | null>("export_png", { sessionId, ...args(doc), frame }),
  saveNew: ({ width, height, rgba }: Snapshot) =>
    invoke<Transfer | null>("save_new_image", { width, height, rgba }),
  save: (doc: Snapshot) => invoke<Snapshot>("save_texture", args(doc)),
  editTimeline: (doc: Snapshot, action: TimelineAction) =>
    invoke<Snapshot>("edit_timeline", { ...args(doc), action }),
  saveTimeline: (doc: Snapshot) => invoke<Snapshot>("save_timeline", args(doc)),
  previewAppend: (doc: Snapshot, at: number) => invoke<Snapshot>("preview_append_frame", { ...args(doc), at }),
  saveCopy: (doc: Snapshot, at: number, fileName: string, newFrame: PixelEdit[]) =>
    invoke<Project["assets"][number]>("save_appended_copy", { ...args(doc), at, fileName, newFrame }),
  diff: (assetId: string) => invoke<Diff>("diff_texture", { assetId }),
  texturePalette: (sessionId: number, doc: Snapshot, scope: PaletteScope, offset: number) =>
    invoke<PaletteSummary>("texture_palette", { sessionId, ...args(doc), scope, offset }),
  projectPalette: (sessionId: number) => invoke<ProjectPalette>("read_project_palette", { sessionId }),
  updatePalette: (sessionId: number, expectedRevision: string, action: PaletteAction) =>
    invoke<PaletteCommit>("update_project_palette", { sessionId, expectedRevision, action }),
  mcpState: () => invoke<McpState>("mcp_state"),
  setMcpEnabled: (enabled: boolean) => invoke<McpState>("set_mcp_enabled", { enabled }),
  mcpProposal: (proposalId: string) => invoke<ProposalDetail>("mcp_proposal", { proposalId }),
  applyProposal: (doc: Snapshot, proposalId: string) => invoke<Snapshot>("apply_mcp_proposal", { ...args(doc), proposalId }),
  rejectProposal: (proposalId: string) => invoke<void>("reject_mcp_proposal", { proposalId }),
};
