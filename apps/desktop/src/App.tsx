import { useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import { api, native, normalizeFailure } from "./api.ts";
import type { Diff, EditorOpen, Failure, McpState, PixelEdit, Point, Project, ProposalDetail, Region, RGBA, Snapshot, TimelineAction } from "./api.ts";
import { Icon, Mark } from "./icons.tsx";
import { PixelCanvas, PreviewTile } from "./PixelCanvas.tsx";
import type { Tool } from "./PixelCanvas.tsx";
import { cssRgb, fitFrame } from "./pixels.ts";
import { createMcpRefresh } from "./mcp-refresh.ts";
import { McpDock } from "./McpDock.tsx";
import { ConnectedPane } from "./ConnectedPane.tsx";
import { MaterialHealth } from "./MaterialHealth.tsx";
import { VersionDialog } from "./VersionDialog.tsx";
import type { HealthAsset, HealthScope } from "./material-health.ts";
import { healthRequest, locateHealthAsset, NEW_HEALTH_ASSET } from "./material-health.ts";
import { candidateFrames, candidatePreview, matchesCandidate } from "./mcp-preview.ts";
import { PalettePane } from "./PalettePane.tsx";
import { TimelinePane } from "./TimelinePane.tsx";
import { atTick, playTimeline, sourceRegion, starts } from "./timeline-clock.ts";
import { nextRecent } from "./palette-state.ts";
import { editDraft, newImage, stepDraft, validSize } from "./precision.ts";
import { currentDiskConflict, detectedDiskConflict, hasRescuableDraft } from "./draft-rescue.ts";
import type { DiskConflict } from "./draft-rescue.ts";
import type { ImageDraft } from "./precision.ts";

const tools = [
  { id: "pen", name: "铅笔", key: "B" }, { id: "erase", name: "橡皮", key: "E" },
  { id: "sample", name: "吸管", key: "I" }, { id: "hand", name: "平移", key: "H" },
  { id: "select", name: "选区", key: "M" },
] as const;
const palette: RGBA[] = [
  [229, 231, 215, 255], [54, 60, 56, 255], [242, 201, 130, 255], [187, 113, 81, 255],
  [106, 139, 106, 255], [117, 167, 147, 255], [81, 123, 163, 255], [133, 112, 158, 255],
  [234, 168, 173, 255], [25, 28, 27, 255], [137, 145, 153, 255], [122, 91, 60, 255],
];
const labels: Record<string, string> = {
  EXTERNAL_CHANGE: "磁盘文件已变更，原文件没有被覆盖。",
  STALE_REVISION: "文档版本已变化。本次操作没有写入。",
  WORKSPACE_BUSY: "这个工作区已被另一工坊或 MCP 占用。请先关闭使用它的程序。",
  DIRTY_BUFFER: "还有未保存的笔触。先保存，或通过“从磁盘重载”明确放弃。",
  READ_ONLY: "此 PNG 的格式暂不支持保真写入。",
  NO_BRIDGE: "请打开桌面客户端。浏览器预览没有本地读写能力。",
  DESKTOP_LINK_BUSY: "另一个像素工坊实例已占用本机联动入口。退出那个实例后再试。",
  STALE_LINK_SESSION: "当前工作区会话已更换，请重新连接 MCP 客户端。",
};
const fileName = (path: string) => path.split("/").at(-1) ?? path;
const number = new Intl.NumberFormat("zh-CN");
const byteSize = (bytes: number) => bytes < 1024 ? bytes + " B" : (bytes / 1024).toFixed(1) + " KB";
const PAGE_SIZE = 120;
type CopyDraft = { doc: Snapshot; at: number; name: string; edits: Map<number, PixelEdit> };
const EMPTY_MCP: McpState = { enabled: false, listening: false, seenCli: false, error: null, proposals: [], activity: [] };

export function App() {
  const [project, setProject] = useState<Project | null>(null);
  const [imageDraft, setImageDraft] = useState<ImageDraft | null>(null);
  const [newSize, setNewSize] = useState<{ w: string; h: string; filled: boolean } | null>(null);
  const newDialog = useRef<HTMLDialogElement>(null);
  const transferDialog = useRef<HTMLDialogElement>(null);
  const [transferOpen, setTransferOpen] = useState(false);
  const [versionOpen, setVersionOpen] = useState(false);
  const [healthOpen, setHealthOpen] = useState(false);
  const [healthScope, setHealthScope] = useState<HealthScope>("selected");
  const [exportFrame, setExportFrame] = useState(-1);
  const fromTransfer = useRef(false);
  const draftGeneration = useRef(0);
  const [healthFocus, setHealthFocus] = useState<{ assetId: string; revision: number; draftKey?: string; frame: number; bounds: Region | null } | null>(null);
  const [doc, setDoc] = useState<Snapshot | null>(null);
  const [baseline, setBaseline] = useState<Snapshot | null>(null);
  const [diff, setDiff] = useState<Diff | null>(null);
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [tool, setTool] = useState<Tool>("pen");
  const [color, setColor] = useState<RGBA>(palette[2]);
  const [point, setPoint] = useState<Point | null>(null);
  const [source, setSource] = useState(-1);
  const [selected, setSelected] = useState(0);
  const [tick, setTick] = useState(0);
  const [compareTiming, setCompareTiming] = useState(false);
  const [copy, setCopy] = useState<CopyDraft | null>(null);
  const [playing, setPlaying] = useState(false);
  const [comparison, setComparison] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [detectedConflict, setDetectedConflict] = useState<DiskConflict | null>(null);
  const [status, setStatus] = useState("选择文件或工作区开始");
  const [busy, setBusy] = useState("");
  const [confirm, setConfirm] = useState<"reload" | "exit" | "discardNew" | null>(null);
  const [inspect, setInspect] = useState(false);
  const [wideInspector, setWideInspector] = useState(() => !matchMedia("(max-width: 790px)").matches);
  const [recent, setRecent] = useState<string[]>([]);
  const [showMcp, setShowMcp] = useState(false);
  const [mcp, setMcp] = useState<McpState>(EMPTY_MCP);
  const [proposalDetail, setProposalDetail] = useState<ProposalDetail | null>(null);
  const [previewFrame, setPreviewFrame] = useState<number | null>(null);
  const mcpRefresh = useRef<ReturnType<typeof createMcpRefresh<McpState>> | null>(null);
  const [mcpListenerError, setMcpListenerError] = useState<string | null>(null);
  const selectedProposal = proposalDetail && mcp.proposals.find(p => p.proposalId === proposalDetail.proposal.proposalId);
  const frames = useMemo(() => doc && proposalDetail && matchesCandidate(doc,selectedProposal)
    ? candidateFrames(doc,proposalDetail.edits) : [], [doc, proposalDetail, selectedProposal?.state, selectedProposal?.assetId, selectedProposal?.baseRevision]);
  const previewTile = previewFrame === null ? null : frames.find(tile => tile.frame === previewFrame);
  const activePreview = Boolean(previewTile);
  const canvasDoc = useMemo(() => doc && activePreview && proposalDetail ? candidatePreview(doc, proposalDetail.edits) : doc,
    [doc, activePreview, proposalDetail]);
  const pendingMcp = mcp.proposals.filter(entry => entry.state === "proposal").length;
  const working = useRef(false);
  // Only dirty documents are kept here; the backend keeps those entries out of eviction.
  const draftBaselines = useRef(new Map<string, Snapshot>());
  const live = useRef({ dirty: false, stroke: false });
  const dialog = useRef<HTMLDialogElement>(null);
  live.current.dirty = Boolean(draftBaselines.current.size || imageDraft || copy || doc?.dirty || doc?.timeline?.dirty);

  const filtered = useMemo(() => {
    const text = query.trim().toLocaleLowerCase();
    return project?.assets.filter(asset => asset.assetId.toLocaleLowerCase().includes(text)) ?? [];
  }, [project, query]);
  const offset = Math.min(page, Math.max(0, Math.ceil(filtered.length / PAGE_SIZE) - 1)) * PAGE_SIZE;
  const displayedDoc = imageDraft?.doc ?? copy?.doc ?? canvasDoc;
  const renderAssetId = imageDraft ? ":new-png" : doc?.assetId;
  const selectedFrame = copy && doc?.animation ? doc.height / doc.animation.frameHeight : previewTile?.frame ?? source;
  const region = useMemo(() => displayedDoc ? sourceRegion(displayedDoc.width, displayedDoc.height,
    displayedDoc.animation, imageDraft ? -1 : selectedFrame) : null,
    [displayedDoc?.width, displayedDoc?.height, displayedDoc?.animation, imageDraft !== null, selectedFrame]);
  const draftClock = useMemo(() => doc?.animation ? starts(doc.animation) : [], [doc?.animation]);
  const savedClock = useMemo(() => doc?.timeline ? starts(doc.timeline.saved) : [], [doc?.timeline]);
  const previewStep = atTick(draftClock, tick);
  const savedStep = atTick(savedClock, tick);
  const totalTicks = Math.max(draftClock.at(-1) ?? 1, compareTiming ? savedClock.at(-1) ?? 1 : 1);
  const previewRegion = doc && (previewStep >= 0 || !doc.animation)
    ? fitFrame(doc.width, doc.height, doc.animation, previewStep) : null;

  function selectStep(index: number) {
    if (working.current || live.current.stroke) return;
    setSelected(index);
    setTick(draftClock[index] ?? 0);
    setPlaying(false);
  }

  function editSource(index: number) {
    if (working.current || live.current.stroke) return;
    setHealthFocus(null);
    setSource(index);
    setPoint(null);
  }

  function setSnapshot(next: Snapshot, updateBase = false) {
    setDoc(next);
    const disk = updateBase ? next : baseline;
    if (updateBase) setBaseline(next);
    if (next.dirty || next.timeline?.dirty) draftBaselines.current.set(next.assetId, disk ?? next);
    else draftBaselines.current.delete(next.assetId);
    setPoint(null);
    if (!next.alphaWritable) {
      setTool(value => value === "erase" ? "pen" : value);
      setColor(([r, g, b, a]) => a === 255 ? [r, g, b, a] : [r, g, b, 255]);
    }
  }

  function newTexture(next: Snapshot | null, verifiedDisk = true) {
    setHealthFocus(null);
    setPreviewFrame(null);
    setDoc(next);
    setBaseline(verifiedDisk && next ? draftBaselines.current.get(next.assetId) ?? next : null);
    setDiff(null);
    setSource(next?.animation?.frames[0]?.index ?? -1);
    setSelected(0);
    setTick(0);
    setCopy(null);
    setPlaying(false);
    setPoint(null);
    if (next && !next.alphaWritable) {
      setTool(value => value === "erase" ? "pen" : value);
      setColor(([r, g, b]) => [r, g, b, 255]);
    }
  }

  function acceptProject(next: Project) {
    if (project?.sessionId !== next.sessionId) {
      setRecent([]);
      draftBaselines.current.clear();
      setDetectedConflict(null);
      setMcp(EMPTY_MCP);
      mcpRefresh.current?.reset();
    }
    setProposalDetail(null);
    setPreviewFrame(null);
    setProject(next);
    setQuery("");
    setPage(0);
  }

  async function run(label: string, action: () => Promise<void>, source?: Snapshot): Promise<boolean> {
    if (!native) { setFailure({ code: "NO_BRIDGE", message: "" }); return false; }
    if (working.current || live.current.stroke) return false;
    working.current = true;
    setBusy(label);
    setFailure(null);
    try {
      await action();
      return true;
    } catch (error) {
      const failure = normalizeFailure(error);
      const external = detectedDiskConflict(failure,project?.sessionId,source);
      if (external) setDetectedConflict(external);
      setFailure(failure);
      setStatus("操作未完成");
      return false;
    } finally {
      working.current = false;
      setBusy("");
    }
  }

  function clean() {
    if (!live.current.dirty) return true;
    setFailure({ code: "DIRTY_BUFFER", message: "" });
    return false;
  }

  const pickWorkspace = () => {
    if (!clean()) return;
    void run("读取工作区", async () => {
      const project = await api.pickWorkspace();
      if (!project) return;
      acceptProject(project);
      newTexture(null);
      setStatus("已打开工作区");
    });
  };

  function openInEditor(opened: EditorOpen, sessionId: number) {
    const snapshot = opened.snapshot;
    newTexture(snapshot,!opened.externalChange);
    if (opened.externalChange) {
      const issue = { code: "EXTERNAL_CHANGE", message: "当前显示的是内存里的未保存草稿，不是磁盘上的最新版。" };
      setDetectedConflict(detectedDiskConflict(issue,sessionId,snapshot));
      setStatus("已打开内存草稿：" + fileName(snapshot.assetId));
    } else setStatus("已打开 " + fileName(snapshot.assetId));
  }

  const pickPng = () => {
    if (!clean()) return;
    void run("打开 PNG", async () => {
      const selected = await api.pickTexture();
      if (!selected) return;
      acceptProject(selected.project);
      openInEditor(selected,selected.project.sessionId);
    });
  };

  const openAsset = (assetId: string) => {
    if (!project || assetId === doc?.assetId || copy || imageDraft) return;
    const sessionId = project.sessionId;
    void run("打开材质", async () => {
      const opened = await api.openForEditor(sessionId,assetId);
      openInEditor(opened,sessionId);
      if (opened.snapshot.dirty && !opened.externalChange) {
        try { setDiff(await api.diff(opened.snapshot.assetId)); } catch { setDiff(null); }
      }
    });
  };

  const closeWorkspace = () => {
    if (!clean()) return;
    void run("关闭工作区", async () => {
      await api.closeWorkspace();
      setProject(null);
      draftBaselines.current.clear();
      setRecent([]);
      setProposalDetail(null);
      mcpRefresh.current?.setVisible(false);
      mcpRefresh.current?.reset(false);
      setMcp(EMPTY_MCP);
      setQuery("");
      setPage(0);
      newTexture(null);
      setStatus("工作区已关闭");
    });
  };

  const mutate = (label: string, action: (snapshot: Snapshot) => Promise<Snapshot>, updateBase = false) => {
    if (!doc) return Promise.resolve(false);
    return run(label, async () => {
      const next = await action(doc);
      setSnapshot(next, updateBase);
      if (updateBase) {
        setPlaying(false);
        setDiff(null);
      } else {
        try { setDiff(await api.diff(next.assetId)); }
        catch { setDiff(null); }
      }
      setStatus(label === "保存文件" ? "已保存到磁盘" : label === "从磁盘重载" ? "已从磁盘重载" : label + "完成");
    }, doc);
  };
  const commit = (edits: PixelEdit[]) => mutate("笔触", async snapshot => {
    const next = await api.edit(snapshot, edits);
    if (snapshot.revision !== next.revision && edits[0]) setRecent(items => nextRecent(items, edits[0].rgba));
    return next;
  });
  function beginImage() {
    if (working.current || live.current.stroke || imageDraft || copy) return;
    setNewSize({ w: "16", h: "16", filled: false });
  }
  function createImage(w: number, h: number, filled: boolean) {
    draftGeneration.current++;
    setImageDraft(newImage(w, h, filled ? color : [0, 0, 0, 0]));
    setNewSize(null); setTool("pen"); setPlaying(false); setPreviewFrame(null); setPoint(null);
    setFailure(null); setStatus("新 PNG 草稿 · 未写入磁盘");
  }
  function commitLocal(edits: PixelEdit[], label: string) {
    if (!imageDraft || working.current) return Promise.resolve(false);
    try {
      setImageDraft(editDraft(imageDraft, edits)); setStatus(label + "完成"); setFailure(null);
      return Promise.resolve(true);
    } catch (error) {
      setFailure(normalizeFailure(error));
      return Promise.resolve(false);
    }
  }
  const undo = () => {
    if (working.current || live.current.stroke) return;
    if (imageDraft) setImageDraft(stepDraft(imageDraft, false));
    else if (!copy && !activePreview && doc?.canUndo) void mutate("撤销", api.undo);
  };
  const redo = () => {
    if (working.current || live.current.stroke) return;
    if (imageDraft) setImageDraft(stepDraft(imageDraft, true));
    else if (!copy && !activePreview && doc?.canRedo) void mutate("重做", api.redo);
  };
  const save = () => {
    if (imageDraft) {
      void run("保存新 PNG", async () => {
        const saved = await api.saveNew(imageDraft.doc);
        if (!saved) return;
        setImageDraft(null);
        if (saved.opened) {
          acceptProject(saved.opened.project);
          newTexture(saved.opened.snapshot);
        }
        setStatus("已保存 " + saved.name + (saved.opened ? "" : " · 未切换当前工作区"));
        if (saved.open_error) setFailure({ code: "OPEN_SAVED", message: "图片已保存，但未能重新打开：" + saved.open_error });
      });
    } else if (!copy && !activePreview && doc?.writable && doc.dirty) void mutate("保存文件", api.save, true);
  };
  const reloadNow = () => {
    if (!doc) return;
    void run("从磁盘重载", async () => {
      const next = await api.reload(doc);
      draftBaselines.current.delete(next.assetId);
      newTexture(next);
      setStatus("已从磁盘重载");
    });
  };
  const reload = () => { if (doc?.dirty || doc?.timeline?.dirty || copy) setConfirm("reload"); else reloadNow(); };

  function importPng() {
    if (!project || imageDraft || copy || activePreview) return;
    setTransferOpen(false);
    void run("导入材质", async () => {
      const result = await api.importPng();
      if (!result) return;
      if (result.opened) {
        acceptProject(result.opened.project);
        newTexture(result.opened.snapshot);
      }
      setStatus("已导入 " + result.name + (result.paired ? " + .mcmeta" : ""));
      if (result.open_error) setFailure({ code: "OPEN_IMPORTED", message: "文件已导入，但未能打开：" + result.open_error });
    });
  }
  const healthDoc = project && doc && !imageDraft && !copy && !activePreview ? doc : null;
  const localDraft = !copy && !activePreview ? imageDraft?.doc : undefined;
  const healthRequests = {
    selected: healthRequest("selected", healthDoc, source),
    changed: !copy && !activePreview && (project || localDraft) ? healthRequest("changed", null, -1, localDraft
      ? { width: localDraft.width, height: localDraft.height, rgba: localDraft.rgba } : undefined) : null,
    "pre-export": healthRequest("pre-export", healthDoc && (exportFrame < 0 || healthDoc.animation) ? healthDoc : null, exportFrame),
  };

  function openHealth(frame?: number) {
    if (working.current || live.current.stroke || !native || copy || activePreview) return;
    fromTransfer.current = frame !== undefined;
    if (fromTransfer.current) setTransferOpen(false);
    setExportFrame(frame ?? -1);
    setHealthScope(frame !== undefined && healthDoc ? "pre-export" : healthDoc ? "selected" : "changed");
    setHealthOpen(true);
  }

  function closeHealth() {
    setHealthOpen(false);
    if (fromTransfer.current) setTransferOpen(true);
    fromTransfer.current = false;
  }

  function canLocateHealth(location: HealthAsset) {
    if (copy || activePreview) return false;
    if (imageDraft) return location.assetId === NEW_HEALTH_ASSET;
    if (location.assetId === doc?.assetId) return Boolean(locateHealthAsset(location, doc, false));
    return location.revision !== null && Boolean(project);
  }

  function focusHealth(location: HealthAsset) {
    setTransferOpen(false);
    const focus = (next: Snapshot, unsaved: boolean) => {
      const target = locateHealthAsset(location,next,unsaved);
      if (!target) {
        setStatus("材质版本或源帧已变，重新体检后再定位");
        return;
      }
      setPlaying(false);
      if (!unsaved) setSource(target.frame);
      setPoint(null);
      setHealthFocus({ assetId: next.assetId, revision: next.revision,
        draftKey: unsaved ? draftGeneration.current + ":" + next.revision : undefined, ...target });
      setStatus("已定位 " + (unsaved ? "未保存新图" : fileName(next.assetId))
        + (target.frame >= 0 ? " · 源帧 F" + target.frame : ""));
    };
    if (imageDraft && location.assetId === NEW_HEALTH_ASSET) focus(imageDraft.doc,true);
    else if (!imageDraft && doc?.assetId === location.assetId) focus(doc,false);
    else if (!imageDraft && canLocateHealth(location)) void run("定位材质", async () => {
      const next = await api.open(location.assetId);
      if (!locateHealthAsset(location,next,false)) { setStatus("材质版本或源帧已变，重新体检后再定位"); return; }
      newTexture(next);
      focus(next,false);
    });
  }
  function exportPng(frame: number | null) {
    if (!project || !doc || imageDraft || copy || activePreview || doc.animationError) return;
    setTransferOpen(false);
    void run("导出副本", async () => {
      const result = await api.exportPng(project.sessionId, doc, frame);
      if (result) setStatus("已导出 " + result.name + (result.paired ? " + .mcmeta" : "") + " · 原文件未改");
    }, doc);
  }

  function rescueDraft() {
    const conflict = currentDiskConflict(detectedConflict, project?.sessionId, doc);
    if (!project || !doc || imageDraft || copy || activePreview || !hasRescuableDraft(doc,conflict)) return;
    void run("从内存另存草稿", async () => {
      const result = await api.rescueTexture(project.sessionId,doc);
      if (result) setStatus("草稿副本已另存到所选位置：" + result.name + (result.paired ? " + .mcmeta" : "") + " · 原材质仍有未保存草稿");
    },doc);
  }

  function editTimeline(action: TimelineAction, pick?: number) {
    if (!doc?.timeline || activePreview || copy) return;
    void run("编辑时序", async () => {
      const previousKey = doc.timeline?.stepKeys[selected];
      const next = await api.editTimeline(doc, action);
      const retained = next.timeline?.stepKeys.indexOf(previousKey ?? -1) ?? -1;
      const index = Math.min(pick ?? (retained >= 0 ? retained : selected), next.animation!.frames.length - 1);
      setSnapshot(next);
      setSelected(index);
      setTick(starts(next.animation!)[index]);
      setPlaying(false);
      setStatus("已更新时序草稿");
    }, doc);
  }

  function saveTiming() {
    if (!doc?.timeline?.dirty || activePreview || copy) return;
    void run("保存时序", async () => {
      setSnapshot(await api.saveTimeline(doc));
      setStatus("已保存 .png.mcmeta，未改动 PNG");
    }, doc);
  }

  function appendFrame(at: number) {
    if (!doc || copy || activePreview) return;
    void run("准备新源帧", async () => {
      const draft = await api.previewAppend(doc, at);
      setCopy({ doc: draft, at, name: fileName(doc.assetId).replace(/\.png$/i, "_animated.png"), edits: new Map() });
      setPlaying(false);
    }, doc);
  }

  async function commitCopy(edits: PixelEdit[]) {
    if (!copy || !doc) return false;
    const next = new Map(copy.edits);
    const rgba = copy.doc.rgba.slice();
    for (const edit of edits) {
      if (edit.y < doc.height || edit.y >= copy.doc.height || edit.x < 0 || edit.x >= copy.doc.width) continue;
      const key = edit.y * copy.doc.width + edit.x;
      edit.rgba.forEach((channel, index) => { rgba[key * 4 + index] = channel; });
      if (edit.rgba.every(value => value === 0)) next.delete(key);
      else next.set(key, edit);
    }
    if (next.size > 65536) {
      setFailure({ code: "LIMIT_EXCEEDED", message: "新帧一次最多修改 65,536 个像素。" });
      return false;
    }
    setCopy({ ...copy, doc: { ...copy.doc, rgba }, edits: next });
    return true;
  }

  function saveCopy() {
    if (!copy || !doc) return;
    void run("另存新图和时序", async () => {
      const next = await api.saveCopy(doc, copy.at, copy.name.trim(), [...copy.edits.values()]);
      setCopy(null);
      setProject(project => project && { ...project, assets: [...project.assets, next].sort((a, b) => a.assetId.localeCompare(b.assetId)) });
      setStatus("已另存 " + fileName(next.assetId) + "；原图和原草稿未改动");
    }, doc);
  }

  function refreshMcp() {
    mcpRefresh.current?.invalidate();
  }

  useEffect(() => {
    if (!native) return;
    let active = true;
    const queue = createMcpRefresh(api.mcpState, setMcp, error => {
      setMcp({ ...EMPTY_MCP, error: normalizeFailure(error).message });
    });
    setMcpListenerError(null);
    mcpRefresh.current = queue;
    const listener = listen("mcp-inbox-changed", () => { if (active) queue.invalidate(); });
    void listener.then(() => { if (active) queue.invalidate(); })
      .catch(error => { if (active) setMcpListenerError(normalizeFailure(error).message); });
    return () => {
      active = false;
      queue.dispose();
      mcpRefresh.current = null;
      void listener.then(unlisten => unlisten()).catch(() => {});
    };
  }, [native]);

  const mcpVisible = showMcp && Boolean(project && !copy && !imageDraft);
  useEffect(() => {
    const sync = () => mcpRefresh.current?.setVisible(mcpVisible && !document.hidden);
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => document.removeEventListener("visibilitychange", sync);
  }, [mcpVisible, native]);

  function toggleMcp() {
    void run(mcp.enabled ? "关闭 MCP 联动" : "开启 MCP 联动", async () => {
      const next = await api.setMcpEnabled(!mcp.enabled);
      mcpRefresh.current?.reset();
      setMcp(next);
      setProposalDetail(null);
      setPreviewFrame(null);
      setStatus(next.enabled ? "当前工作区允许 MCP 查看和提案" : "MCP 联动已关闭");
    });
  }

  function selectProposal(proposalId: string) {
    void run("读取 MCP 候选", async () => {
      setProposalDetail(await api.mcpProposal(proposalId));
      setPreviewFrame(null);
      refreshMcp();
    });
  }

  function mcpPreview(frame: number | null) {
    if (frame === null) { setPreviewFrame(null); return; }
    if (working.current || live.current.stroke || !frames.some(tile => tile.frame === frame)) return;
    setPlaying(false);
    setPoint(null);
    setPreviewFrame(frame);
  }
  function applyMcp() {
    if (!selectedProposal || !matchesCandidate(doc,selectedProposal)) return;
    void mutate("采纳 MCP 候选到草稿", snapshot => api.applyProposal(snapshot, selectedProposal.proposalId))
      .then(ok => { if (ok) setPreviewFrame(null); });
  }

  function rejectMcp() {
    if (!selectedProposal || selectedProposal.state !== "proposal") return;
    void run("拒绝 MCP 候选", async () => {
      await api.rejectProposal(selectedProposal.proposalId);
      setPreviewFrame(null);
      setStatus("已拒绝 MCP 候选，文件未改动");
    });
  }

  useEffect(() => {
    if (newSize && !newDialog.current?.open) newDialog.current?.showModal();
    if (!newSize && newDialog.current?.open) newDialog.current.close();
  }, [newSize !== null]);

  useEffect(() => {
    if (transferOpen && !transferDialog.current?.open) transferDialog.current?.showModal();
    if (!transferOpen && transferDialog.current?.open) transferDialog.current.close();
  }, [transferOpen]);

  useEffect(() => {
    if (confirm && dialog.current && !dialog.current.open) dialog.current.showModal();
    if (!confirm && dialog.current?.open) dialog.current.close();
  }, [confirm]);

  useEffect(() => {
    if (!native) return;
    let active = true;
    let dispose: (() => void) | undefined;
    void getCurrentWindow().onCloseRequested(event => {
      if (working.current || live.current.stroke) {
        event.preventDefault();
        return;
      }
      if (live.current.dirty) {
        event.preventDefault();
        setConfirm("exit");
      }
    }).then(unsubscribe => { if (active) dispose = unsubscribe; else unsubscribe(); })
      .catch(error => { if (active) setFailure(normalizeFailure(error)); });
    return () => { active = false; dispose?.(); };
  }, []);

  useEffect(() => {
    const media = matchMedia("(max-width: 790px)");
    const update = () => setWideInspector(!media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.target instanceof HTMLElement && event.target.closest(".palette-pane,.animation-editor,.copy-edit")) return;
      const editable = event.target instanceof HTMLElement && event.target.closest("input,textarea,[contenteditable]");
      if (event.isComposing || event.keyCode === 229 || confirm || newSize || transferOpen || healthOpen || versionOpen) return;
      const value = event.key.toLowerCase();
      const command = event.ctrlKey || event.metaKey;
      if (command && value === "s") { event.preventDefault(); save(); }
      if (command && value === "n" && !editable) { event.preventDefault(); beginImage(); }
      if (command && value === "o") { event.preventDefault(); pickPng(); }
      if (editable) return;
      if (command && value === "z") { event.preventDefault(); if (event.shiftKey) redo(); else undo(); }
      if (command && value === "y") { event.preventDefault(); redo(); }
      if (!command && !event.altKey) {
        const next = tools.find(item => item.key.toLowerCase() === value)?.id;
        if (next && (next !== "erase" || displayedDoc?.alphaWritable) && (next !== "select" || !copy && !activePreview && displayedDoc?.writable && (!doc?.animationError || imageDraft))) setTool(next);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  useEffect(() => {
    if (!playing) return;
    return playTimeline(draftClock, tick, setTick, () => setPlaying(false), {
      now: () => performance.now(),
      arm: (callback, delay) => window.setTimeout(callback, delay),
      disarm: timer => window.clearTimeout(timer),
      hidden: () => document.hidden,
      observeVisibility: callback => {
        document.addEventListener("visibilitychange", callback);
        return () => document.removeEventListener("visibilitychange", callback);
      },
    });
    // Use the displayed tick when starting/reconfiguring; ticking must not restart the timer.
  }, [playing, draftClock]);

  const visibleDoc = imageDraft?.doc ?? doc;
  const name = visibleDoc && fileName(visibleDoc.assetId);
  const canSave = Boolean(imageDraft || doc?.dirty && doc.writable) && !busy && !activePreview && !copy;
  const selectionNote = animationNote(doc, source);
  const count = diff?.revision === doc?.revision ? diff?.changedPixels : undefined;
  const conflict = currentDiskConflict(detectedConflict,project?.sessionId,doc);
  const showReload = Boolean(conflict || failure?.code === "STALE_REVISION");
  const showRescue = native && !imageDraft && !copy && !activePreview && hasRescuableDraft(doc,conflict);
  const issue = conflict?.cause ?? failure;
  const notice = issue && (labels[issue.code] ?? issue.message);
  const animation = doc?.animation;
  const alphaWritable = displayedDoc?.alphaWritable !== false;

  return <main className={"desk" + (inspect ? " inspector-open" : "")}>
    <header className="project-bar">
      <div className="brand"><Mark/><div><h1>像素工坊</h1><span>MINECRAFT TEXTURE WORKBENCH</span></div></div>
      <div className="project-actions">
        <button className="btn mcp-toggle" aria-pressed={showMcp} onClick={() => {
          if (showMcp) { setPreviewFrame(null); mcpRefresh.current?.setVisible(false); }
          setShowMcp(!showMcp);
          if (!showMcp) refreshMcp();
        }}>MCP {showMcp && pendingMcp > 0 && <span className="mcp-badge">{pendingMcp}</span>}</button>
        <button className="btn" disabled={Boolean(busy)} onClick={pickWorkspace}><Icon name="folder"/> 工作区</button>
        <button className="btn" title="Ctrl+N" disabled={Boolean(busy || imageDraft || copy)} onClick={beginImage}><Icon name="plus"/> 新建 PNG</button>
        <button className="btn" title="Ctrl+O" disabled={Boolean(busy)} onClick={pickPng}><Icon name="file"/> 打开 PNG</button>
        <button className="btn" disabled={Boolean(busy || copy || imageDraft || activePreview)}
          onClick={() => { if (!working.current && !live.current.stroke) setTransferOpen(true); }}>导入 / 导出</button>
        <button className="btn" disabled={!native || Boolean(busy)}
          onClick={() => { if (!working.current && !live.current.stroke) setVersionOpen(true); }}><Icon name="diff"/> 版本对照</button>
        <button className="btn primary" title="Ctrl+S" disabled={!canSave} onClick={save}><Icon name="save"/> 保存</button>
      </div>
    </header>

    <div className="work-area">
      <aside className="asset-rail" aria-label="资源浏览器">
        <div className="panel-title"><span className="kicker">01 / ASSETS</span><h2>材质资源</h2></div>
        {project && <div className="root-title"><Icon name="folder"/><span title={project.name}>{project.name}</span>
          <button className="icon-btn" title="关闭工作区" aria-label="关闭工作区" disabled={Boolean(busy)} onClick={closeWorkspace}><Icon name="close" size={15}/></button></div>}
        {project ? <>
          <label className="filter"><Icon name="search" size={15}/>
            <input value={query} placeholder="筛选材质" aria-label="筛选材质" onChange={event => { setQuery(event.target.value); setPage(0); }}/>
          </label>
          <div className="asset-count mono">{number.format(filtered.length)} / {number.format(project.assets.length)} PNG</div>
          <div className="asset-list">
            {filtered.slice(offset, offset + PAGE_SIZE).map(asset => <button key={asset.assetId} className="asset"
              title={asset.assetId} aria-current={doc?.assetId === asset.assetId ? "true" : undefined}
              disabled={Boolean(busy || copy || imageDraft)} onClick={() => openAsset(asset.assetId)}>
              <Icon name="image" size={16}/><span><strong>{fileName(asset.assetId)}</strong>
                <small>{asset.sizeBytes === 0 && draftBaselines.current.has(asset.assetId) ? "内存草稿 · 未列入磁盘" : asset.assetId.includes("/") ? asset.assetId.slice(0, asset.assetId.lastIndexOf("/")) : byteSize(asset.sizeBytes)}</small></span>
              {draftBaselines.current.has(asset.assetId) && <i aria-label="未保存"/>}
            </button>)}
            {!filtered.length && <p className="quiet">没有匹配的 PNG。</p>}
          </div>
          {filtered.length > PAGE_SIZE && <div className="page-nav">
            <button className="icon-btn" aria-label="上一页" onClick={() => setPage(Math.floor(offset / PAGE_SIZE) - 1)} disabled={!offset}><Icon name="previous"/></button>
            <span className="mono">{Math.floor(offset / PAGE_SIZE) + 1}/{Math.ceil(filtered.length / PAGE_SIZE)}</span>
            <button className="icon-btn" aria-label="下一页" onClick={() => setPage(Math.floor(offset / PAGE_SIZE) + 1)} disabled={offset + PAGE_SIZE >= filtered.length}><Icon name="next"/></button>
          </div>}
        </> : <p className="quiet rail-note">打开 Minecraft 工程或资源包后，可按相对路径筛选材质。</p>}
      </aside>

      <section className="editor" aria-label="编辑区">
        <div className="file-bar">
          <div className="file-title"><Icon name="image"/><div><strong title={visibleDoc?.assetId}>{name ?? "新工作区"}</strong>
            {visibleDoc && <small title={visibleDoc.assetId}>{imageDraft ? "内存草稿" : visibleDoc.assetId}</small>}</div>
            {(imageDraft || doc?.dirty || doc?.timeline?.dirty) && <span className="dirty-point" title="未保存"/>}
          </div>
          <div className="editor-actions">
            <button className="btn compact health-entry" disabled={!native || Boolean(busy) || !healthRequests.changed}
              onClick={() => openHealth()}>材质体检</button>
            <button className="icon-btn" aria-label="撤销" title="撤销 · Ctrl+Z" disabled={!visibleDoc?.canUndo || Boolean(busy) || activePreview || Boolean(copy)} onClick={undo}><Icon name="undo"/></button>
            <button className="icon-btn" aria-label="重做" title="重做 · Ctrl+Shift+Z" disabled={!visibleDoc?.canRedo || Boolean(busy) || activePreview || Boolean(copy)} onClick={redo}><Icon name="redo"/></button>
            {imageDraft ? <button className="btn compact" disabled={Boolean(busy)} onClick={() => setConfirm("discardNew")}>放弃新建</button>
              : <button className="icon-btn" aria-label="从磁盘重载" title="从磁盘重载" disabled={!doc || Boolean(busy)} onClick={reload}><Icon name="reload"/></button>}
            <button className="icon-btn inspector-toggle" aria-label="查看检查器" aria-pressed={inspect} onClick={() => setInspect(!inspect)}><Icon name="diff"/></button>
          </div>
        </div>
        {notice && <div className="notice" role="alert">
          <span>{notice}{issue?.message && labels[issue.code] && <small>{issue.message}</small>}
            {showRescue && <small>可用内存中的像素和时序另存副本；不会重载源文件，也不会把原草稿标记为已保存。</small>}
            {conflict && failure && failure.code !== "EXTERNAL_CHANGE" && <small>{labels[failure.code] ?? failure.message}</small>}</span>
          <div className="notice-actions">
            {showRescue && <button className="btn primary compact" disabled={Boolean(busy)} onClick={rescueDraft}>从内存另存草稿</button>}
            {showReload && <button className="btn compact" disabled={Boolean(busy)} onClick={reload}>检查并重载</button>}
            <button className="icon-btn" aria-label="关闭提示" disabled={Boolean(busy)}
              onClick={() => { setFailure(null); setDetectedConflict(null); }}><Icon name="close"/></button>
          </div>
        </div>}

        <McpDock visible={showMcp && !copy && !imageDraft} key={project?.sessionId ?? 0} state={mcpListenerError && !mcp.error ? { ...mcp, error: mcpListenerError } : mcp} detail={proposalDetail} doc={doc}
          busy={Boolean(busy)} workspace={Boolean(project)} frames={frames} previewFrame={previewTile?.frame ?? null}
          onClose={() => { mcpRefresh.current?.setVisible(false); setShowMcp(false); setPreviewFrame(null); }}
          onToggle={toggleMcp} onSelect={selectProposal} onFocus={openAsset} onPreview={mcpPreview}
          onApply={applyMcp} onReject={rejectMcp}/>
        {displayedDoc && region ? <>
          <div className="tool-strip" role="group" aria-label="编辑工具">
            {tools.map(item => <button key={item.id} className="tool-btn"
              aria-pressed={tool === item.id} title={item.name + " · " + item.key}
              disabled={item.id === "erase" && !alphaWritable || item.id === "select" && (!displayedDoc.writable || !!copy || activePreview || !!doc?.animationError && !imageDraft)}
              onClick={() => setTool(item.id)}><Icon name={item.id}/><span>{item.name}</span><kbd>{item.key}</kbd></button>)}
            <label className="active-color" aria-label="画笔颜色">
              <span className="checker"><span style={{backgroundColor: "rgba(" + color.slice(0, 3).join(",") + "," + color[3] / 255 + ")"}}/></span>
              <input aria-label="画笔颜色" type="color" value={cssRgb(color)}
                onChange={event => {
                  const hex = event.currentTarget.value;
                  setColor(value => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16)).concat(value[3]) as RGBA);
                }}/>
            </label>
            {imageDraft && <label className="draft-alpha">Alpha
              <input aria-label="新图笔色 Alpha" type="number" min={0} max={255} value={color[3]}
                onChange={e => {
                  const n = e.target.valueAsNumber;
                  if (Number.isInteger(n) && n >= 0 && n <= 255) setColor(([r,g,b]) => [r,g,b,n]);
                }}/></label>}
          </div>
          {!displayedDoc.writable && <p className="read-only"><Icon name="lock"/> {displayedDoc.readOnlyReason ?? "此 PNG 只能查看，不会转换或写入。"}</p>}

          {activePreview && <p className="mcp-preview-banner" role="status"><Icon name="diff"/> 只读候选预览{previewTile && previewTile.frame >= 0 ? " · 源帧 F" + previewTile.frame : ""} · 未采纳、未写入磁盘</p>}
          {copy && <section className="copy-edit">
            <strong>新源帧 · 只编辑新增图块</strong>
            <span>另存会复制当前像素与时序草稿，不会写入原文件。</span>
            <label>同目录新文件名 <input aria-label="副本文件名" value={copy.name} disabled={Boolean(busy)}
              onChange={event => setCopy({ ...copy, name: event.target.value })}/></label>
            <button className="btn compact" disabled={Boolean(busy)} onClick={() => { setCopy(null); setFailure(null); }}>放弃副本</button>
            <button className="btn primary compact" disabled={Boolean(busy) || !copy.name.trim()} onClick={saveCopy}>另存 PNG 和时序</button>
          </section>}
          <PixelCanvas key={renderAssetId + (copy ? ":new-frame" : "")} doc={displayedDoc} region={region} tool={tool} color={color}
            changeBounds={activePreview && !imageDraft ? previewTile?.bounds ?? null
              : !imageDraft && comparison && diff?.revision === doc?.revision ? diff?.bounds ?? null : null}
            healthFocus={healthFocus?.assetId === displayedDoc.assetId && healthFocus.revision === displayedDoc.revision
              && healthFocus.frame === (imageDraft ? -1 : selectedFrame)
              && healthFocus.draftKey === (imageDraft ? draftGeneration.current + ":" + displayedDoc.revision : undefined)
              && !activePreview && !copy ? healthFocus : null}
            selectionNote={!imageDraft ? selectionNote : undefined}
            onTransform={copy || activePreview || doc?.animationError && !imageDraft ? undefined
              : edits => imageDraft ? commitLocal(edits, "选区变换") : mutate("选区变换", current => api.edit(current, edits))}
            busy={Boolean(busy) || activePreview} onCommit={imageDraft ? edits => commitLocal(edits, "笔触") : copy ? commitCopy : commit} onPoint={setPoint} onSample={setColor}
            onStroke={value => { live.current.stroke = value; }}/>
          {!imageDraft && doc?.animationError && <p className="read-only" role="status">动画元数据不可用：{doc.animationError}</p>}
          {doc && animation && !copy && !imageDraft && <TimelinePane key={"timeline:" + doc.assetId} doc={doc} selected={selected} playhead={previewStep}
            playing={playing} source={source} busy={Boolean(busy) || activePreview}
            select={selectStep} play={() => {
              if (tick >= (draftClock.at(-1) ?? 0)) setTick(0);
              setPlaying(value => !value);
            }} editSource={editSource}
            edit={editTimeline} save={saveTiming} append={appendFrame}/>}
        </> : <div className="welcome">
          <div className="welcome-inner">
            <Mark size={74}/>
            <span className="kicker">LOCAL TEXTURE STUDIO</span>
            <h2>从一格像素开始</h2>
            <p>{project ? "从左侧选一张材质，也可以直接打开 PNG。" : "打开一张 PNG，或者导入一整个 Minecraft 资源目录。"}<br/>
              {native ? "画布修改只在你点击保存时写入原文件。" : "本地文件编辑须通过桌面客户端打开。"}</p>
            <button className="btn primary" onClick={pickPng} disabled={Boolean(busy)}><Icon name="file"/> 打开 PNG <kbd>Ctrl O</kbd></button>
          </div>
        </div>}
      </section>

      <aside className="inspector" aria-label="材质检查器">
        <div className="panel-title"><span className="kicker">02 / INSPECT</span><h2>检查器</h2></div>
        {native && project && doc && !copy && !imageDraft && <ConnectedPane key={project.sessionId+":"+doc.assetId} sessionId={project.sessionId}
          assetId={doc.assetId} revision={doc.revision} visible={wideInspector || inspect} busy={Boolean(busy)} onOpen={openAsset}/>}
        {project && !copy && !imageDraft && <PalettePane key={String(project.sessionId) + ":" + project.projectPalette} project={project}
          doc={doc} source={source} color={color} defaults={palette} recent={recent} visible={wideInspector || inspect}
          busy={Boolean(busy)} onPick={value => {
            if (!working.current && !live.current.stroke) setColor(value);
          }}/>}
        {imageDraft && region ? <section className="inspect-pane"><div className="pane-label"><h3>未保存预览</h3></div>
          <div className="preview-well"><PreviewTile doc={imageDraft.doc} region={region} size={112} label="新 PNG 预览"/></div>
          <p>RGBA8 · {imageDraft.doc.width} × {imageDraft.doc.height}</p></section> : doc && !copy ? <>
          <section className="inspect-pane">
            <div className="pane-label"><h3>材质预览</h3><span className="mono">{playing ? "PLAY" : animation ? "FRAME" : "STATIC"}</span></div>
            <div className="preview-well">{previewRegion ? <PreviewTile doc={doc} region={previewRegion} size={112} label="材质预览"/> : <p>草稿已播完</p>}</div>
            <div className="stat-row"><span>原图尺寸</span><span className="mono">{doc.width} × {doc.height}</span></div>
            {animation && <>
              <div className="stat-row"><span>播放步 / 源帧</span><span className="mono">{previewStep < 0 ? "已播完" : (previewStep + 1) + " / F" + animation.frames[previewStep]?.index}</span></div>
              <div className="stat-row"><span>时间（20 TPS 参考）</span><span className="mono">{tick} tick</span></div>
              {totalTicks > 1 && <input className="timeline-scrub" aria-label="预览位置（tick）" type="range" min={0}
                max={totalTicks - 1} value={Math.min(tick, totalTicks - 1)} disabled={Boolean(busy)} onChange={event => {
                  const value = Number(event.target.value);
                  setPlaying(false); setTick(value);
                  const index = atTick(draftClock, value);
                  if (index >= 0) setSelected(index);
                }}/>}
              {doc.timeline && <button className="btn compact" aria-pressed={compareTiming}
                onClick={() => {
                  if (compareTiming && previewStep < 0) setTick(0);
                  setCompareTiming(value => !value);
                }}>对照已保存动画</button>}
              {compareTiming && doc.timeline && baseline && <div className="comparison">
                <figure>{savedStep < 0 ? <p>已播完</p> : <PreviewTile doc={baseline}
                  region={fitFrame(doc.width, doc.height, doc.timeline.saved, savedStep)} size={58} label="已保存时序"/>}
                  <figcaption>磁盘 · 同一 tick</figcaption></figure>
                <figure>{previewRegion ? <PreviewTile doc={doc} region={previewRegion} size={58} label="草稿时序"/> : <p>已播完</p>}<figcaption>草稿 · 同一 tick</figcaption></figure>
              </div>}
            </>}
          </section>

          <section className="inspect-pane">
            <div className="pane-label"><h3>磁盘对比</h3><button className="icon-btn toggle" title="显示对比区域"
              aria-label="显示磁盘对比区域" aria-pressed={comparison} onClick={() => setComparison(!comparison)}><Icon name="diff"/></button></div>
            <div className="stat-row"><span>改动像素</span><span className="mono">{count !== undefined ? number.format(count) : doc.dirty ? "未获取" : "0"}</span></div>
            {count !== undefined && <div className="stat-row"><span>可见像素</span><span className="mono">{number.format(diff!.visibleChangedPixels)}</span></div>}
            {comparison && baseline && region && baseline.width === doc.width && baseline.height === doc.height &&
              <div className="comparison"><figure><PreviewTile doc={baseline} region={region} size={58} label="保存基线"/><figcaption>保存基线</figcaption></figure>
                <figure><PreviewTile doc={doc} region={region} size={58} label="当前画布"/><figcaption>当前画布</figcaption></figure></div>}
          </section>
        </> : <p className="quiet rail-note">打开材质后可查看像素、动画序列和与磁盘的差异。</p>}
      </aside>
    </div>
    <footer className="status-line" aria-live="polite">
      <span><span className={"status-light" + (live.current.dirty ? " warm" : "")}/>{busy || status}</span>
      <span className="mono">{point ? "X " + point.x + "  Y " + point.y : recordStatus(visibleDoc)}</span>
      <span className="status-local"><Icon name="lock" size={13}/> 本地工作区</span>
    </footer>

    {versionOpen && <VersionDialog key={project?.sessionId ?? 0} sessionId={project?.sessionId ?? 0}
      initialAsset={imageDraft ? "" : doc?.assetId ?? ""} onClose={() => setVersionOpen(false)}/>}

    <MaterialHealth key={project?.sessionId ?? "standalone:" + draftGeneration.current} sessionId={project?.sessionId ?? 0} open={healthOpen}
      scope={healthScope} requests={healthRequests} draft={healthRequests.changed?.scope === "changed" ? healthRequests.changed.draft : undefined}
      draftKey={localDraft ? draftGeneration.current + ":" + localDraft.revision : undefined}
      selectedLabel={healthDoc ? fileName(healthDoc.assetId) + (source < 0 ? "" : " · 源帧 F" + source) : "无选中材质"}
      exportLabel={healthDoc ? fileName(healthDoc.assetId) + (exportFrame < 0 ? " · 整份材质（含适用的 .mcmeta）" : " · 源帧 F" + exportFrame + "（不含 .mcmeta）") : "无选中材质"}
      onScope={setHealthScope} onClose={closeHealth} onLocate={focusHealth} canLocate={canLocateHealth}/>

    <dialog ref={transferDialog} aria-labelledby="transfer-title" onCancel={() => setTransferOpen(false)}>
      <h2 id="transfer-title">导入 / 导出材质</h2>
      <section className="transfer-option"><div><strong>导入到工作区</strong>
        <p>{project ? "复制 PNG 及同名 .png.mcmeta，不移动原件。" : "先打开要接收材质的工作区。"} </p></div>
        <button className="btn" onClick={project ? importPng : () => { setTransferOpen(false); pickWorkspace(); }}>
          {project ? "导入 PNG" : "打开工作区"}</button>
      </section>
      <section className="transfer-option"><div><strong>导出 Minecraft 材质</strong>
        <p>{doc?.animationError ? "请先修复无效的动画配置。" : "包含当前像素和时序草稿，但不会保存或覆盖原件。"}</p></div>
        <div className="health-export-actions">
          <button className="btn compact" disabled={!healthDoc} onClick={() => openHealth(-1)}>导出前体检</button>
          <button className="btn primary" disabled={!doc || Boolean(doc.animationError)} onClick={() => exportPng(null)}>导出材质</button>
        </div>
      </section>
      {animation && <section className="transfer-option"><div><strong>导出当前编辑源帧 F{source}</strong>
        <p>{doc?.sourceBitDepth !== 8 ? "源图不是 8 位通道，无法保真导出 RGBA8。"
          : "静态 RGBA8 PNG，不附带时序，不取播放指针。"}</p></div>
        <div className="health-export-actions">
          <button className="btn compact" disabled={!healthDoc || source < 0} onClick={() => openHealth(source)}>源帧导出前体检</button>
          <button className="btn" disabled={source < 0 || doc?.sourceBitDepth !== 8} onClick={() => exportPng(source)}>导出源帧</button>
        </div>
      </section>}
      <div className="dialog-actions"><button className="btn" onClick={() => setTransferOpen(false)}>关闭</button></div>
    </dialog>

    <dialog ref={newDialog} onCancel={() => setNewSize(null)} aria-labelledby="new-image-title">
      {newSize && <form onSubmit={e => {
        e.preventDefault(); if (validSize(Number(newSize.w), Number(newSize.h))) createImage(Number(newSize.w), Number(newSize.h), newSize.filled);
      }}>
        <h2 id="new-image-title">新建 PNG</h2>
        <p>先在画布绘制，保存时才选择文件位置。</p>
        <div className="precision-row">{[16, 32, 64, 128].map(n =>
          <button type="button" className="btn compact" key={n} onClick={() => setNewSize({ ...newSize, w: String(n), h: String(n) })}>{n} × {n}</button>)}</div>
        <div className="precision-row">
          <label>宽 <input type="number" min={1} max={8192} aria-label="图片宽度" value={newSize.w} onChange={e => setNewSize({ ...newSize, w: e.target.value })}/></label>
          <label>高 <input type="number" min={1} max={8192} aria-label="图片高度" value={newSize.h} onChange={e => setNewSize({ ...newSize, h: e.target.value })}/></label>
          <label><input type="checkbox" checked={newSize.filled} onChange={e => setNewSize({ ...newSize, filled: e.target.checked })}/>用当前笔色填充</label>
        </div>
        {!validSize(Number(newSize.w), Number(newSize.h)) && <p role="alert">每边 1–8192 px，合计最多 1,048,576 像素。</p>}
        <div className="dialog-actions"><button type="button" className="btn" onClick={() => setNewSize(null)}>取消</button>
          <button className="btn primary" disabled={!validSize(Number(newSize.w), Number(newSize.h))}>创建草稿</button></div>
      </form>}
    </dialog>

    <dialog ref={dialog} onCancel={() => setConfirm(null)} aria-labelledby="confirm-title">
      <h2 id="confirm-title">{confirm === "reload" ? "从磁盘重载材质？" : confirm === "discardNew" ? "放弃新 PNG？" : "关闭像素工坊？"}</h2>
      <p>{confirm === "discardNew" ? "只放弃未保存的新图，不影响原工作区草稿。" : "尚未保存的像素、时序或副本会被放弃，不覆盖磁盘文件。"}</p>
      <div className="dialog-actions">
        <button className="btn" autoFocus onClick={() => setConfirm(null)}>保留笔触</button>
        <button className="btn primary" onClick={() => {
          const choice = confirm;
          setConfirm(null);
          if (choice === "reload") reloadNow();
          if (choice === "discardNew") { setImageDraft(null); setPoint(null); setFailure(null); setStatus("已放弃新建草稿"); }
          if (choice === "exit") void getCurrentWindow().destroy().catch(error => setFailure(normalizeFailure(error)));
        }}>{confirm === "reload" ? "放弃并重载" : confirm === "discardNew" ? "放弃新图" : "放弃并关闭"}</button>
      </div>
    </dialog>
  </main>;
}

function animationNote(doc: Snapshot | null, source: number) {
  if (!doc?.animation || source < 0) return undefined;
  const count = doc.animation.frames.filter(step => step.index === source).length;
  return count > 1 ? "源帧 F" + source + " 被 " + count + " 个播放步共享。" : "只编辑源帧 F" + source + "。";
}

function recordStatus(doc: Snapshot | null) {
  if (!doc) return "尚未打开材质";
  return "r" + doc.revision + "  /  " + (doc.writable ? doc.dirty ? "未保存" : "无未保存改动" : "只读");
}
