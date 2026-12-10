import { useEffect, useRef, useState } from "react";
import { api, normalizeFailure } from "./api.ts";
import type { Failure, Point, Region } from "./api.ts";
import type { VersionCompare, VersionConflict, VersionSheet } from "./version-compare.ts";
import { canSaveVersion, frameCount, physicalRegion, rasterViewport, sharedViewport, versionStatus, visibleMarker } from "./version-compare.ts";

const sides = { base:"共同基线", ours:"本方", theirs:"对方" } as const;
type Side = keyof typeof sides;

function VersionPreview({ side, sheet, region, view, marker, refName, hasBase }: {
  side: Side; sheet: VersionSheet | null; region: Region | null; view: Region; marker: Point | null;
  refName: string | null; hasBase: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const raster = rasterViewport(view);
  useEffect(() => {
    const ctx = canvas.current?.getContext("2d");
    if (!ctx || !sheet || !region) return;
    const image = ctx.createImageData(raster.width,raster.height);
    const xScale = view.width / raster.width, yScale = view.height / raster.height;
    if (xScale === 1 && yScale === 1) {
      const columns = Math.min(view.width,region.width - view.x);
      const rows = Math.min(view.height,region.height - view.y);
      if (columns > 0 && rows > 0) for (let y = 0; y < rows; y++) {
        const offset = ((region.y + view.y + y) * sheet.width + region.x + view.x) * 4;
        image.data.set(sheet.rgba.slice(offset,offset + columns * 4),y * view.width * 4);
      }
    } else for (let y = 0; y < raster.height; y++) {
      const sy = view.y + Math.floor((y + .5) * yScale);
      if (sy >= region.height) break;
      for (let x = 0; x < raster.width; x++) {
        const sx = view.x + Math.floor((x + .5) * xScale);
        if (sx >= region.width) break;
        const at = ((region.y + sy) * sheet.width + region.x + sx) * 4;
        const to = (y * raster.width + x) * 4;
        for (let c = 0; c < 4; c++) image.data[to+c] = sheet.rgba[at+c];
      }
    }
    ctx.putImageData(image,0,0);
  }, [sheet,region?.x,region?.y,region?.width,region?.height,view.x,view.y,view.width,view.height]);
  return <figure className="version-preview" aria-label={sides[side]}>
    <figcaption><strong>{sides[side]}</strong>{refName && <small className="mono" title={refName}>{refName.slice(0,12)}</small>}</figcaption>
    {sheet && region ? <>
      <div className="version-preview-image" style={{width: "min(100%, " + (140 * view.width / view.height) + "px)", aspectRatio: view.width + "/" + view.height}}>
        <canvas ref={canvas} width={raster.width} height={raster.height} aria-label={sides[side] + "像素预览"}/>
        {marker && marker.x + view.x < region.width && marker.y + view.y < region.height &&
          <svg className="version-marker" viewBox={"0 0 " + view.width + " " + view.height} aria-hidden="true">
            <rect x={marker.x} y={marker.y} width={1} height={1} fill="none" stroke="#2a1c15" strokeWidth={4} vectorEffect="non-scaling-stroke"/>
            <rect x={marker.x} y={marker.y} width={1} height={1} fill="none" stroke="#ffd17f" strokeWidth={2} vectorEffect="non-scaling-stroke"/>
          </svg>}
      </div>
      <small className="version-sheet-label">{sheet.width}×{sheet.height} px{region.width !== sheet.width || region.height !== sheet.height
        ? " · 图块 " + region.width + "×" + region.height + "，源图起点 (" + region.x + ", " + region.y + ")" : ""}</small>
      {sheet.sidecarBytes != null && <small className="version-sheet-label">.mcmeta · {sheet.sidecarBytes} B</small>}
      {sheet.readOnlyReason && <small className="version-sheet-label" title={sheet.readOnlyReason}>只读预览：{sheet.readOnlyReason}</small>}
    </> : <div className="version-unavailable">
      {sheet ? "此版本没有这一物理源帧。" : side === "base" && !hasBase ? "没有可用的共同版本；不会进行三方合并。" : "此版本不包含该材质（不存在或已删除）。"}
    </div>}
  </figure>;
}

function VersionResults({ result, busy, onSave }: { result: VersionCompare; busy: boolean; onSave: () => void }) {
  const [frame,setFrame] = useState(-1);
  const [zoom,setZoom] = useState(1);
  const [selected,setSelected] = useState<number | null>(null);
  const c = result.comparison;
  const visibleSides: Side[] = result.mode === "git" ? ["base","ours","theirs"] : ["ours","theirs"];
  const sheets = visibleSides.map(side => c[side]);
  const regions = sheets.map(sheet => physicalRegion(sheet,frame));
  const conflict: VersionConflict | null = selected === null ? null : c.conflicts[selected] ?? null;
  const center = conflict && (frame < 0 || frame === (conflict.sourceFrame ?? 0))
    ? {x: frame < 0 ? conflict.x : conflict.frameX, y: frame < 0 ? conflict.y : conflict.frameY } : null;
  const view = sharedViewport(regions,zoom,center);
  const marker = visibleMarker(conflict,frame,view);
  const count = frameCount(sheets);
  const animated = sheets.some(sheet => Boolean(sheet?.frameWidth && sheet.frameHeight));

  function focus(index: number) {
    const target = c.conflicts[index];
    if (!target) return;
    setSelected(index);
    setFrame(target.sourceFrame ?? -1);
    const targetFrame = target.sourceFrame ?? -1;
    const longest = Math.max(...sheets.map(sheet => {
      const rect = physicalRegion(sheet,targetFrame);
      return rect ? Math.max(rect.width,rect.height) : 1;
    }));
    setZoom(Math.max(4,Math.ceil(longest / 32)));
  }

  return <section className="version-result" aria-label="对照结果">
    <div className="version-outcome" role="status">
      <strong>{versionStatus[c.status]}</strong>
      {c.reason && <span>{c.reason}</span>}
    </div>
    <div className="version-controls">
      {animated && <label>同步源帧 <select aria-label="同步源帧" value={frame} onChange={e => setFrame(Number(e.currentTarget.value))}>
        <option value={-1}>整张源图</option>
        {Array.from({length:count},(_,i) => <option value={i} key={i}>F{i}</option>)}
      </select></label>}
      <label>同步缩放 <select aria-label="同步缩放" value={zoom} onChange={e => setZoom(Number(e.currentTarget.value))}>
        <option value={1}>适应视口</option><option value={2}>2×</option><option value={4}>4×</option><option value={8}>8×</option>
        {![1,2,4,8].includes(zoom) && <option value={zoom}>定位缩放 {zoom}×</option>}
      </select></label>
      {rasterViewport(view).width < view.width || rasterViewport(view).height < view.height
        ? <span className="version-sheet-label">预览已缩放；定位仍使用原图坐标。</span> : null}
      {conflict && <span className="mono" role="status">{conflict.sourceFrame === null ? "整张图" : "源帧 F" + conflict.sourceFrame}
        {" · 源图 (" + conflict.x + ", " + conflict.y + ")"}
        {conflict.sourceFrame !== null && " · 帧内 (" + conflict.frameX + ", " + conflict.frameY + ")"}</span>}
    </div>
    <div className={"version-previews" + (visibleSides.length === 2 ? " copies" : "")}>
      {visibleSides.map((side,i) => <VersionPreview key={side} side={side} sheet={c[side]} region={regions[i]}
        view={view} marker={marker} refName={result.refs[side]} hasBase={Boolean(result.refs.base)}/>)}
    </div>
    {c.status === "conflict" && <section className="version-conflicts" aria-label="版本冲突">
      <strong>{c.conflictCount ? c.conflictCount + " 个像素冲突" : "此冲突没有可标记的像素坐标"}</strong>
      {c.conflictCount > c.conflicts.length && <span> · 以下仅显示前 {c.conflicts.length} 个</span>}
      {c.conflicts.length > 0 && <div>
        {c.conflicts.map((item,index) => <button className="btn compact" key={item.x + ":" + item.y}
          aria-pressed={selected === index} onClick={() => focus(index)}>
          冲突 {index + 1} · {item.sourceFrame === null ? "源图" : "F" + item.sourceFrame} · ({item.x}, {item.y})
        </button>)}
      </div>}
    </section>}
    {canSaveVersion(result) && <div className="version-save">
      <span>仅另存候选，不覆盖原件，也不会写入或合并分支。</span>
      <button className="btn primary compact" disabled={busy} onClick={onSave}>另存候选</button>
    </div>}
  </section>;
}

export function VersionDialog({ sessionId, initialAsset, onClose }: { sessionId: number; initialAsset: string; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [refs,setRefs] = useState<string[]>([]);
  const [refsPending,setRefsPending] = useState(sessionId !== 0);
  const [refFailure,setRefFailure] = useState<Failure | null>(null);
  const [mode,setMode] = useState<"git"|"copies">(sessionId ? "git" : "copies");
  const [asset,setAsset] = useState(initialAsset);
  const [ours,setOurs] = useState("");
  const [theirs,setTheirs] = useState("");
  const [busy,setBusy] = useState(false);
  const [failure,setFailure] = useState<Failure | null>(null);
  const [result,setResult] = useState<VersionCompare | null>(null);
  const [resultKey,setResultKey] = useState(0);
  const [saved,setSaved] = useState<string | null>(null);
  const working = useRef(false);

  useEffect(() => { dialog.current?.showModal(); }, []);
  useEffect(() => {
    if (!sessionId) return;
    let live = true;
    void api.versionRefs(sessionId).then(items => {
      if (!live) return;
      setRefs(items);
      setOurs(items.includes("HEAD") ? "HEAD" : items[0] ?? "");
      if (!items.length) setMode("copies");
    }).catch(error => {
      if (live) { setRefFailure(normalizeFailure(error)); setMode("copies"); }
    }).finally(() => { if (live) setRefsPending(false); });
    return () => { live = false; };
  }, [sessionId]);

  function reset() { setResult(null); setSaved(null); setFailure(null); }

  async function perform(run: () => Promise<void>) {
    if (working.current) return;
    working.current = true;
    setBusy(true);
    setFailure(null);
    try { await run(); }
    catch (error) { setFailure(normalizeFailure(error)); }
    finally { working.current = false; setBusy(false); }
  }

  function compare() {
    if (mode === "git" && (!asset.trim() || !refs.includes(ours) || !refs.includes(theirs))) return;
    void perform(async () => {
      reset();
      const compared = mode === "git" ? await api.versionCompare(sessionId,asset.trim(),ours,theirs)
        : await api.versionCompareCopies(sessionId);
      if (compared) { setResult(compared); setResultKey(key => key + 1); }
    });
  }

  function save() {
    if (!canSaveVersion(result) || !result?.comparisonId) return;
    const id = result.comparisonId;
    void perform(async () => {
      const name = await api.versionSaveCandidate(sessionId,id);
      if (name !== null) setSaved(name);
    });
  }

  function dismiss() {
    if (working.current) return;
    dialog.current?.close();
    onClose();
  }

  return <dialog ref={dialog} className="version-dialog" aria-labelledby="version-title"
    onCancel={event => { event.preventDefault(); dismiss(); }}>
    <h2 id="version-title">材质版本对照</h2>
    <p>仅查看已提交版本或明确选择的副本；不读取画布草稿，不切换分支、不提交、不推送。</p>
    <div className="version-modes" role="group" aria-label="对照模式">
      <button className="btn compact" disabled={busy || !refs.length} aria-pressed={mode === "git"}
        onClick={() => { reset(); setMode("git"); }}>Git 版本</button>
      <button className="btn compact" disabled={busy || refsPending} aria-pressed={mode === "copies"}
        onClick={() => { reset(); setMode("copies"); }}>两个 PNG 副本</button>
    </div>
    {refsPending && <p role="status">正在查找本地 Git 引用…</p>}
    {refFailure && <p className="version-error" role="alert">{refFailure.message}</p>}
    {mode === "git" && !refsPending && refs.length > 0 && <form className="version-form" onSubmit={e => { e.preventDefault(); compare(); }}>
      <label>材质相对路径<input aria-label="材质相对路径" value={asset} maxLength={512} disabled={busy} placeholder="assets/…/textures/…png"
        onChange={e => { setAsset(e.currentTarget.value); reset(); }}/></label>
      <label>本方 Git 引用<select aria-label="本方 Git 引用" value={ours} disabled={busy} onChange={e => { setOurs(e.currentTarget.value); reset(); }}>
        <option value="">选择本方</option>{refs.map(ref => <option key={ref} value={ref}>{ref}</option>)}</select></label>
      <label>对方 Git 引用<select aria-label="对方 Git 引用" value={theirs} disabled={busy} onChange={e => { setTheirs(e.currentTarget.value); reset(); }}>
        <option value="">选择对方</option>{refs.map(ref => <option key={ref} value={ref}>{ref}</option>)}</select></label>
      <button className="btn primary compact" type="submit" disabled={busy || !asset.trim() || !ours || !theirs}>比较版本</button>
    </form>}
    {mode === "copies" && <div className="version-copy-entry">
      <p>{sessionId && !refs.length ? "没有可比较的本地 Git 引用。还可以" : ""}选择两个 PNG 做只读对照。没有共同基线，不生成合并候选。</p>
      <button className="btn primary compact" disabled={busy} onClick={compare}>选择两个 PNG</button>
    </div>}
    {busy && <p role="status">等待文件选择或处理结果…</p>}
    {failure && <p className="version-error" role="alert">{failure.message} <small>{failure.code}</small></p>}
    {result && <VersionResults key={resultKey} result={result} busy={busy} onSave={save}/>}
    {saved !== null && <p role="status">候选已另存：<span className="mono">{saved}</span>。原件与分支未改。</p>}
    <div className="dialog-actions"><button className="btn" disabled={busy} onClick={dismiss}>关闭版本对照</button></div>
  </dialog>;
}
