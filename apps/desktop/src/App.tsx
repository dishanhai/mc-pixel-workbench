import { useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import { api, native, normalizeFailure } from "./api.ts";
import type { Diff, Failure, McpState, PixelEdit, Point, Project, ProposalDetail, RGBA, Snapshot } from "./api.ts";
import { Icon, Mark } from "./icons.tsx";
import { PixelCanvas, PreviewTile } from "./PixelCanvas.tsx";
import type { Tool } from "./PixelCanvas.tsx";
import { cssRgb, fitFrame } from "./pixels.ts";
import { McpDock } from "./McpDock.tsx";
import { candidatePreview, stepForEdit } from "./mcp-preview.ts";
import { PalettePane } from "./PalettePane.tsx";
import { nextRecent } from "./palette-state.ts";

const tools = [
  { id: "pen", name: "铅笔", key: "B" }, { id: "erase", name: "橡皮", key: "E" },
  { id: "sample", name: "吸管", key: "I" }, { id: "hand", name: "平移", key: "H" },
] as const;
const palette: RGBA[] = [
  [229, 231, 215, 255], [54, 60, 56, 255], [242, 201, 130, 255], [187, 113, 81, 255],
  [106, 139, 106, 255], [117, 167, 147, 255], [81, 123, 163, 255], [133, 112, 158, 255],
  [234, 168, 173, 255], [25, 28, 27, 255], [137, 145, 153, 255], [122, 91, 60, 255],
];
const labels: Record<string, string> = {
  EXTERNAL_CHANGE: "磁盘文件已变更。未覆盖原文件，你的画布修改仍在。",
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
const EMPTY_MCP: McpState = { enabled: false, listening: false, seenCli: false, error: null, proposals: [] };

export function App() {
  const [project, setProject] = useState<Project | null>(null);
  const [doc, setDoc] = useState<Snapshot | null>(null);
  const [baseline, setBaseline] = useState<Snapshot | null>(null);
  const [diff, setDiff] = useState<Diff | null>(null);
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [tool, setTool] = useState<Tool>("pen");
  const [color, setColor] = useState<RGBA>(palette[2]);
  const [point, setPoint] = useState<Point | null>(null);
  const [step, setStep] = useState(-1);
  const [previewStep, setPreviewStep] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [comparison, setComparison] = useState(false);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [status, setStatus] = useState("选择文件或工作区开始");
  const [busy, setBusy] = useState("");
  const [confirm, setConfirm] = useState<"reload" | "exit" | null>(null);
  const [inspect, setInspect] = useState(false);
  const [wideInspector, setWideInspector] = useState(() => !matchMedia("(max-width: 790px)").matches);
  const [recent, setRecent] = useState<string[]>([]);
  const [showMcp, setShowMcp] = useState(false);
  const [mcp, setMcp] = useState<McpState>(EMPTY_MCP);
  const [proposalDetail, setProposalDetail] = useState<ProposalDetail | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const mcpRefresh = useRef(0);
  const selectedProposal = proposalDetail && mcp.proposals.find(p => p.proposalId === proposalDetail.proposal.proposalId);
  const activePreview = Boolean(previewing && selectedProposal?.state === "proposal" &&
    selectedProposal.assetId === doc?.assetId && selectedProposal.baseRevision === doc?.revision);
  const canvasDoc = useMemo(() => doc && activePreview && proposalDetail ? candidatePreview(doc, proposalDetail.edits) : doc,
    [doc, activePreview, proposalDetail]);
  const pendingMcp = mcp.proposals.filter(entry => entry.state === "proposal").length;
  const frameRegions = useMemo(() => doc?.animation?.frames.map((_, index) =>
    fitFrame(doc.width, doc.height, doc.animation, index)) ?? [], [doc]);
  const working = useRef(false);
  const live = useRef({ dirty: false, stroke: false });
  const dialog = useRef<HTMLDialogElement>(null);
  live.current.dirty = Boolean(doc?.dirty);

  const filtered = useMemo(() => {
    const text = query.trim().toLocaleLowerCase();
    return project?.assets.filter(asset => asset.assetId.toLocaleLowerCase().includes(text)) ?? [];
  }, [project, query]);
  const offset = Math.min(page, Math.max(0, Math.ceil(filtered.length / PAGE_SIZE) - 1)) * PAGE_SIZE;
  const region = useMemo(() => doc ? fitFrame(doc.width, doc.height, doc.animation, step) : null, [doc, step]);
  const previewRegion = useMemo(() => doc
    ? fitFrame(doc.width, doc.height, doc.animation, playing ? previewStep : Math.max(0, step))
    : null, [doc, playing, previewStep, step]);

  function setSnapshot(next: Snapshot, updateBase = false) {
    setDoc(next);
    if (updateBase) setBaseline(next);
    setPoint(null);
    if (!next.alphaWritable) {
      setTool(value => value === "erase" ? "pen" : value);
      setColor(([r, g, b, a]) => a === 255 ? [r, g, b, a] : [r, g, b, 255]);
    }
  }

  function newTexture(next: Snapshot | null) {
    setPreviewing(false);
    setDoc(next);
    setBaseline(next);
    setDiff(null);
    setStep(next?.animation ? 0 : -1);
    setPreviewStep(0);
    setPlaying(false);
    setPoint(null);
    if (next) setSnapshot(next, true);
  }

  function acceptProject(next: Project) {
    if (project?.sessionId !== next.sessionId) setRecent([]);
    setProposalDetail(null);
    setPreviewing(false);
    setProject(next);
    setQuery("");
    setPage(0);
  }

  async function run(label: string, action: () => Promise<void>): Promise<boolean> {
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
      setFailure(failure);
      setStatus("操作未完成");
      return false;
    } finally {
      working.current = false;
      setBusy("");
    }
  }

  function clean() {
    if (!doc?.dirty) return true;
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

  const pickPng = () => {
    if (!clean()) return;
    void run("打开 PNG", async () => {
      const selected = await api.pickTexture();
      if (!selected) return;
      acceptProject(selected.project);
      newTexture(selected.snapshot);
      setStatus("已打开 " + fileName(selected.snapshot.assetId));
    });
  };

  const openAsset = (assetId: string) => {
    if (assetId === doc?.assetId || !clean()) return;
    void run("打开材质", async () => {
      newTexture(await api.open(assetId));
      setStatus("已打开 " + fileName(assetId));
    });
  };

  const closeWorkspace = () => {
    if (!clean()) return;
    void run("关闭工作区", async () => {
      await api.closeWorkspace();
      setProject(null);
      setRecent([]);
      setProposalDetail(null);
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
        setStep(previous => next.animation ? Math.min(previous, next.animation.frames.length - 1) : -1);
        setPlaying(false);
        setDiff(null);
      } else {
        try { setDiff(await api.diff(next.assetId)); }
        catch { setDiff(null); }
      }
      setStatus(label === "保存文件" ? "已保存到磁盘" : label === "从磁盘重载" ? "已从磁盘重载" : label + "完成");
    });
  };
  const commit = (edits: PixelEdit[]) => mutate("笔触", async snapshot => {
    const next = await api.edit(snapshot, edits);
    if (snapshot.revision !== next.revision && edits[0]) setRecent(items => nextRecent(items, edits[0].rgba));
    return next;
  });
  const undo = () => { if (!activePreview && doc?.canUndo) void mutate("撤销", api.undo); };
  const redo = () => { if (!activePreview && doc?.canRedo) void mutate("重做", api.redo); };
  const save = () => { if (!activePreview && doc?.writable && doc.dirty) void mutate("保存文件", api.save, true); };
  const reload = () => { if (doc?.dirty) setConfirm("reload"); else void mutate("从磁盘重载", api.reload, true); };

  function refreshMcp() {
    if (!native) return;
    const id = ++mcpRefresh.current;
    void api.mcpState().then(state => {
      if (id === mcpRefresh.current) setMcp(state);
    }).catch(error => {
      if (id === mcpRefresh.current) setMcp({ ...EMPTY_MCP, error: normalizeFailure(error).message });
    });
  }

  useEffect(() => {
    if (!native) return;
    let active = true;
    const listener = listen("mcp-inbox-changed", () => { if (active) refreshMcp(); });
    void listener.then(() => { if (active) refreshMcp(); })
      .catch(error => { if (active) setMcp({ ...EMPTY_MCP, error: normalizeFailure(error).message }); });
    return () => {
      active = false;
      mcpRefresh.current++;
      void listener.then(unlisten => unlisten()).catch(() => {});
    };
  }, []);

  function toggleMcp() {
    void run(mcp.enabled ? "关闭 MCP 联动" : "开启 MCP 联动", async () => {
      const next = await api.setMcpEnabled(!mcp.enabled);
      mcpRefresh.current++;
      setMcp(next);
      setProposalDetail(null);
      setPreviewing(false);
      setStatus(next.enabled ? "当前工作区允许 MCP 查看和提案" : "MCP 联动已关闭");
    });
  }

  function selectProposal(proposalId: string) {
    void run("读取 MCP 候选", async () => {
      setProposalDetail(await api.mcpProposal(proposalId));
      setPreviewing(false);
      refreshMcp();
    });
  }

  function mcpPreview() {
    if (activePreview) { setPreviewing(false); return; }
    if (!doc || !proposalDetail?.edits[0]) return;
    setPlaying(false);
    setStep(stepForEdit(doc, proposalDetail.edits[0]));
    setPreviewing(true);
  }

  function applyMcp() {
    if (!selectedProposal || !doc || selectedProposal.state !== "proposal") return;
    void mutate("采纳 MCP 候选到草稿", snapshot => api.applyProposal(snapshot, selectedProposal.proposalId))
      .then(ok => { if (ok) setPreviewing(false); });
  }

  function rejectMcp() {
    if (!selectedProposal || selectedProposal.state !== "proposal") return;
    void run("拒绝 MCP 候选", async () => {
      await api.rejectProposal(selectedProposal.proposalId);
      setPreviewing(false);
      setStatus("已拒绝 MCP 候选，文件未改动");
    });
  }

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
      if (event.target instanceof HTMLElement && event.target.closest(".palette-pane")) return;
      const editable = event.target instanceof HTMLElement && event.target.closest("input,textarea,[contenteditable]");
      if (event.isComposing || event.keyCode === 229 || confirm) return;
      const value = event.key.toLowerCase();
      const command = event.ctrlKey || event.metaKey;
      if (command && value === "s") { event.preventDefault(); save(); }
      if (command && value === "o") { event.preventDefault(); pickPng(); }
      if (editable) return;
      if (command && value === "z") { event.preventDefault(); if (event.shiftKey) redo(); else undo(); }
      if (command && value === "y") { event.preventDefault(); redo(); }
      if (!command && !event.altKey) {
        const next = tools.find(item => item.key.toLowerCase() === value)?.id;
        if (next && (next !== "erase" || doc?.alphaWritable)) setTool(next);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  useEffect(() => {
    const animation = doc?.animation;
    if (!playing || !animation || animation.frames.length < 2) return;
    const frame = animation.frames[previewStep];
    if (!frame) return;
    const timeout = window.setTimeout(() => setPreviewStep((previewStep + 1) % animation.frames.length),
      Math.min(2_147_483_647, frame.time * 50));
    return () => window.clearTimeout(timeout);
  }, [doc?.animation, previewStep, playing]);

  const name = doc && fileName(doc.assetId);
  const canSave = Boolean(doc?.dirty && doc.writable) && !busy && !activePreview;
  const count = diff?.revision === doc?.revision ? diff?.changedPixels : undefined;
  const diskConflict = failure?.code === "EXTERNAL_CHANGE" || failure?.code === "STALE_REVISION";
  const notice = failure && (labels[failure.code] ?? failure.message);
  const animation = doc?.animation;
  const alphaWritable = doc?.alphaWritable !== false;

  return <main className={"desk" + (inspect ? " inspector-open" : "")}>
    <header className="project-bar">
      <div className="brand"><Mark/><div><h1>像素工坊</h1><span>MINECRAFT TEXTURE WORKBENCH</span></div></div>
      <div className="project-actions">
        <button className="btn mcp-toggle" aria-pressed={showMcp} onClick={() => {
          if (showMcp) setPreviewing(false);
          setShowMcp(!showMcp);
          if (!showMcp) refreshMcp();
        }}>MCP {pendingMcp > 0 && <span className="mcp-badge">{pendingMcp}</span>}</button>
        <button className="btn" disabled={Boolean(busy)} onClick={pickWorkspace}><Icon name="folder"/> 工作区</button>
        <button className="btn" title="Ctrl+O" disabled={Boolean(busy)} onClick={pickPng}><Icon name="file"/> 打开 PNG</button>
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
              disabled={Boolean(busy)} onClick={() => openAsset(asset.assetId)}>
              <Icon name="image" size={16}/><span><strong>{fileName(asset.assetId)}</strong>
                <small>{asset.assetId.includes("/") ? asset.assetId.slice(0, asset.assetId.lastIndexOf("/")) : byteSize(asset.sizeBytes)}</small></span>
              {doc?.assetId === asset.assetId && doc.dirty && <i aria-label="未保存"/>}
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
          <div className="file-title"><Icon name="image"/><div><strong title={doc?.assetId}>{name ?? "新工作区"}</strong>
            {doc && <small title={doc.assetId}>{doc.assetId}</small>}</div>
            {doc?.dirty && <span className="dirty-point" title="未保存"/>}
          </div>
          <div className="editor-actions">
            <button className="icon-btn" aria-label="撤销" title="撤销 · Ctrl+Z" disabled={!doc?.canUndo || Boolean(busy) || activePreview} onClick={undo}><Icon name="undo"/></button>
            <button className="icon-btn" aria-label="重做" title="重做 · Ctrl+Shift+Z" disabled={!doc?.canRedo || Boolean(busy) || activePreview} onClick={redo}><Icon name="redo"/></button>
            <button className="icon-btn" aria-label="从磁盘重载" title="从磁盘重载" disabled={!doc || Boolean(busy)} onClick={reload}><Icon name="reload"/></button>
            <button className="icon-btn inspector-toggle" aria-label="查看检查器" aria-pressed={inspect} onClick={() => setInspect(!inspect)}><Icon name="diff"/></button>
          </div>
        </div>
        {notice && <div className="notice" role="alert">
          <span>{notice}{failure?.message && labels[failure.code] && <small>{failure.message}</small>}</span>
          {diskConflict && <button className="btn compact" onClick={reload}>检查并重载</button>}
          <button className="icon-btn" aria-label="关闭提示" onClick={() => setFailure(null)}><Icon name="close"/></button>
        </div>}

        {showMcp && <McpDock state={mcp} detail={proposalDetail} doc={doc}
          busy={Boolean(busy)} workspace={Boolean(project)} previewing={activePreview}
          onClose={() => { setShowMcp(false); setPreviewing(false); }}
          onToggle={toggleMcp} onSelect={selectProposal} onFocus={openAsset} onPreview={mcpPreview}
          onApply={applyMcp} onReject={rejectMcp}/>}
        {doc && canvasDoc && region ? <>
          <div className="tool-strip" role="group" aria-label="编辑工具">
            {tools.map(item => <button key={item.id} className="tool-btn"
              aria-pressed={tool === item.id} title={item.name + " · " + item.key}
              disabled={item.id === "erase" && !alphaWritable}
              onClick={() => setTool(item.id)}><Icon name={item.id}/><span>{item.name}</span><kbd>{item.key}</kbd></button>)}
            <label className="active-color" aria-label="画笔颜色">
              <span className="checker"><span style={{backgroundColor: "rgba(" + color.slice(0, 3).join(",") + "," + color[3] / 255 + ")"}}/></span>
              <input aria-label="画笔颜色" type="color" value={cssRgb(color)}
                onChange={event => {
                  const hex = event.currentTarget.value;
                  setColor(value => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16)).concat(value[3]) as RGBA);
                }}/>
            </label>
          </div>
          {!doc.writable && <p className="read-only"><Icon name="lock"/> {doc.readOnlyReason ?? "此 PNG 只能查看，不会转换或写入。"}</p>}

          {activePreview && <p className="mcp-preview-banner" role="status"><Icon name="diff"/> MCP 候选预览 · 未写入画布或磁盘</p>}
          <PixelCanvas key={doc.assetId} doc={canvasDoc} region={region} tool={tool} color={color}
            changeBounds={activePreview ? selectedProposal?.diff.bounds ?? null
              : comparison && diff?.revision === doc.revision ? diff?.bounds ?? null : null}
            busy={Boolean(busy)} onCommit={commit} onPoint={setPoint} onSample={setColor}
            onStroke={value => { live.current.stroke = value; }}/>
          {doc.animationError && <p className="read-only" role="status">动画元数据不可用：{doc.animationError}</p>}
          {animation && <div className="timeline" aria-label="动画时间线">
            <header>
              <button className="icon-btn toggle" aria-label={playing ? "暂停动画预览" : "播放动画预览"} aria-pressed={playing}
                disabled={animation.frames.length < 2} onClick={() => { setPreviewStep(Math.max(0, step)); setPlaying(!playing); }}><Icon name={playing ? "pause" : "play"}/></button>
              <div><strong>动画序列</strong><small>{animation.frames.length} 步{animation.interpolate ? " · 逐帧预览，不插值" : ""}</small></div>
              <button className="btn compact" aria-pressed={step === -1} onClick={() => { setStep(-1); setPlaying(false); }}>整张</button>
            </header>
            <div className="frame-strip">
              {animation.frames.map((frame, index) => <button key={index} className={"frame" + (playing && previewStep === index ? " playing" : "")}
                aria-pressed={step === index} title={"播放第 " + (index + 1) + " 步 · 源帧 " + frame.index}
                onClick={() => { setStep(index); setPreviewStep(index); setPlaying(false); }}>
                <span className="preview-box"><PreviewTile doc={doc} region={frameRegions[index]} size={26} label="源帧缩略图"/></span>
                <span><b>{String(index + 1).padStart(2, "0")}</b><small>帧 {frame.index} · {frame.time}t</small></span>
              </button>)}
            </div>
          </div>}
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
        {project && <PalettePane key={String(project.sessionId) + ":" + project.projectPalette} project={project}
          doc={doc} step={step} color={color} defaults={palette} recent={recent} visible={wideInspector || inspect}
          busy={Boolean(busy)} onPick={value => {
            if (!working.current && !live.current.stroke) setColor(value);
          }}/>}
        {doc && previewRegion ? <>
          <section className="inspect-pane">
            <div className="pane-label"><h3>材质预览</h3><span className="mono">{playing ? "PLAY" : animation ? "FRAME" : "STATIC"}</span></div>
            <div className="preview-well"><PreviewTile doc={doc} region={previewRegion} size={112} label="材质预览"/></div>
            <div className="stat-row"><span>原图尺寸</span><span className="mono">{doc.width} × {doc.height}</span></div>
            {animation && <div className="stat-row"><span>播放步 / 源帧</span><span className="mono">{(playing ? previewStep : Math.max(0, step)) + 1} / {animation.frames[playing ? previewStep : Math.max(0, step)]?.index}</span></div>}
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
      <span><span className={"status-light" + (doc?.dirty ? " warm" : "")}/>{busy || status}</span>
      <span className="mono">{point ? "X " + point.x + "  Y " + point.y : recordStatus(doc)}</span>
      <span className="status-local"><Icon name="lock" size={13}/> 本地工作区</span>
    </footer>

    <dialog ref={dialog} onCancel={() => setConfirm(null)} aria-labelledby="confirm-title">
      <h2 id="confirm-title">{confirm === "reload" ? "从磁盘重载材质？" : "关闭像素工坊？"}</h2>
      <p>画布中尚未保存的笔触会被放弃。磁盘上的文件不会被覆盖。</p>
      <div className="dialog-actions">
        <button className="btn" autoFocus onClick={() => setConfirm(null)}>保留笔触</button>
        <button className="btn primary" onClick={() => {
          const choice = confirm;
          setConfirm(null);
          if (choice === "reload") void mutate("从磁盘重载", api.reload, true);
          if (choice === "exit") void getCurrentWindow().destroy().catch(error => setFailure(normalizeFailure(error)));
        }}>{confirm === "reload" ? "放弃并重载" : "放弃并关闭"}</button>
      </div>
    </dialog>
  </main>;
}

function recordStatus(doc: Snapshot | null) {
  if (!doc) return "尚未打开材质";
  return "r" + doc.revision + "  /  " + (doc.writable ? doc.dirty ? "未保存" : "无未保存改动" : "只读");
}
