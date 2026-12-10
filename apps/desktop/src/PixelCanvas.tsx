import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as Pointer } from "react";
import type { PixelEdit, Point, Region, RGBA, Snapshot } from "./api.ts";
import { Icon } from "./icons.tsx";
import { intersect, line, place, pointAt, rgbaAt, STEPS } from "./pixels.ts";
import type { Viewport } from "./pixels.ts";

import { patchPixels, selectionBetween, transform } from "./precision.ts";
import type { Turn } from "./precision.ts";

export type Tool = "pen" | "erase" | "sample" | "hand" | "select";
type Active = { id: number; kind: "selection"; start: Point }
  | { id: number; kind: "pan"; start: Point; origin: Point }
  | { id: number; kind: "stroke"; last: Point | null; color: RGBA; edits: Map<number, PixelEdit> };

function blit(canvas: HTMLCanvasElement, doc: Snapshot, region: Region) {
  canvas.width = region.width;
  canvas.height = region.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const image = ctx.createImageData(region.width, region.height);
  for (let y = 0; y < region.height; y++) {
    const start = ((region.y + y) * doc.width + region.x) * 4;
    image.data.set(doc.rgba.slice(start, start + region.width * 4), y * region.width * 4);
  }
  ctx.putImageData(image, 0, 0);
}

export function PreviewTile({ doc, region, size = 82, label }: {
  doc: Snapshot; region: Region; size?: number; label: string;
}) {
  const ref = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    if (ref.current) blit(ref.current, doc, region);
  }, [doc, region]);
  const scale = Math.min(size / region.width, size / region.height);
  const factor = scale >= 1 ? Math.floor(scale) : scale;
  return <canvas ref={ref} aria-label={label} style={{
    width: Math.max(1, Math.floor(region.width * factor)),
    height: Math.max(1, Math.floor(region.height * factor)),
  }} className="texture-mini"/>;
}

const zero = { x: 0, y: 0 };
export function PixelCanvas({ doc, region, tool, color, busy, changeBounds, healthFocus, selectionNote, onTransform, onCommit, onSample, onPoint, onStroke }: {
  doc: Snapshot; region: Region; tool: Tool; color: RGBA; busy: boolean;
  changeBounds: Region | null;
  healthFocus?: { bounds: Region | null } | null;
  selectionNote?: string;
  onTransform?: (edits: PixelEdit[]) => Promise<boolean>;
  onCommit: (edits: PixelEdit[]) => Promise<boolean>;
  onSample: (rgba: RGBA) => void;
  onPoint: (point: Point | null) => void;
  onStroke: (active: boolean) => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const source = useRef<HTMLCanvasElement | null>(null);
  const checker = useRef<HTMLCanvasElement | null>(null);
  const scheduled = useRef(0);
  const gesture = useRef<Active | null>(null);
  const cursor = useRef<Point | null>(null);
  const drawNow = useRef<() => void>(() => {});
  const [view, setView] = useState<Viewport>({ width: 1, height: 1, dpr: 1 });
  const [zoom, setZoom] = useState<number | null>(null);
  const [pan, setPan] = useState<Point>(zero);
  const [grid, setGrid] = useState(true);
  const [dragging, setDragging] = useState(false);
  const placement = place(view, region, zoom, pan);
  const [selection, setSelection] = useState<Region | null>(null);
  const [target, setTarget] = useState<Point>(zero);
  const [turn, setTurn] = useState<Turn>("none");
  const [copyArea, setCopyArea] = useState(false);
  const [clip, setClip] = useState(false);
  const selecting = tool === "select" && Boolean(onTransform) && doc.writable;
  const result = useMemo(() => selecting && selection && !dragging
    ? transform(doc, region, selection, target, turn, copyArea, clip) : null,
    [selecting, selection, target, turn, copyArea, clip, dragging, doc, region]);
  const preview = useMemo(() => result?.edits.length
    ? { ...doc, rgba: patchPixels(doc, result.edits) } : doc, [doc, result]);

  function choose(rect: Region) {
    setSelection(rect);
    setTarget({ x: rect.x, y: rect.y });
    setTurn("none");
  }
  useLayoutEffect(() => { setSelection(null); }, [region.x, region.y, region.width, region.height]);
  useLayoutEffect(() => {
    if (!healthFocus) return;
    const { bounds } = healthFocus;
    const fit = place(view, region, null, zero);
    setZoom(null);
    setPan(bounds ? {
      x: fit.scale * (region.width / 2 - (bounds.x - region.x + bounds.width / 2)),
      y: fit.scale * (region.height / 2 - (bounds.y - region.y + bounds.height / 2)),
    } : zero);
    setSelection(null);
  }, [healthFocus, region, view]);

  useLayoutEffect(() => {
    const el = stage.current;
    if (!el) return;
    let media: MediaQueryList | undefined;
    function measure() {
      if (!el) return;
      const dpr = window.devicePixelRatio || 1;
      const width = Math.max(1, Math.round(el.clientWidth * dpr));
      const height = Math.max(1, Math.round(el.clientHeight * dpr));
      setView(previous => previous.width === width && previous.height === height && previous.dpr === dpr
        ? previous : { width, height, dpr });
    }
    function watchScale() {
      media?.removeEventListener("change", watchScale);
      measure();
      media = matchMedia("(resolution: " + window.devicePixelRatio + "dppx)");
      media.addEventListener("change", watchScale);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    watchScale();
    return () => {
      observer.disconnect();
      media?.removeEventListener("change", watchScale);
      cancelAnimationFrame(scheduled.current);
      scheduled.current = 0;
      onStroke(false);
    };
  }, []);

  const draw = () => {
    if (scheduled.current) return;
    scheduled.current = requestAnimationFrame(() => {
      scheduled.current = 0;
      drawNow.current();
    });
  };

  const resetPreview = () => {
    const tile = source.current ??= document.createElement("canvas");
    blit(tile, preview, region);
    draw();
  };

  useLayoutEffect(() => {
    if (gesture.current?.kind === "stroke") { gesture.current = null; onStroke(false); }
    cursor.current = null;
    resetPreview();
  }, [preview, region]);

  useLayoutEffect(() => {
    drawNow.current = () => {
      const c = canvas.current, tile = source.current;
      const ctx = c?.getContext("2d");
      if (!c || !ctx || !tile) return;
      ctx.clearRect(0, 0, c.width, c.height);
      ctx.imageSmoothingEnabled = false;
      const { scale, x, y } = placement, w = tile.width * scale, h = tile.height * scale;
      if (!checker.current) {
        checker.current = document.createElement("canvas");
        checker.current.width = checker.current.height = 16;
        const patternContext = checker.current.getContext("2d")!;
        patternContext.fillStyle = "#353b36";
        patternContext.fillRect(0, 0, 16, 16);
        patternContext.fillStyle = "#2b302c";
        patternContext.fillRect(0, 0, 8, 8);
        patternContext.fillRect(8, 8, 8, 8);
      }
      ctx.fillStyle = ctx.createPattern(checker.current, "repeat") ?? "#353b36";
      ctx.fillRect(x, y, w, h);
      ctx.drawImage(tile, x, y, w, h);
      if (grid && scale >= 9 * view.dpr) {
        ctx.strokeStyle = "#e0ead72e";
        ctx.lineWidth = 1;
        ctx.beginPath();
        const left = Math.max(1, Math.ceil(-x / scale));
        const top = Math.max(1, Math.ceil(-y / scale));
        const right = Math.min(tile.width - 1, Math.floor((c.width - x) / scale));
        const bottom = Math.min(tile.height - 1, Math.floor((c.height - y) / scale));
        for (let col = left; col <= right; col++) {
          const px = x + col * scale + .5;
          ctx.moveTo(px, y);
          ctx.lineTo(px, y + h);
        }
        for (let row = top; row <= bottom; row++) {
          const py = y + row * scale + .5;
          ctx.moveTo(x, py);
          ctx.lineTo(x + w, py);
        }
        ctx.stroke();
      }
      ctx.lineWidth = 1;
      ctx.strokeStyle = "#8b998b";
      ctx.strokeRect(x - .5, y - .5, w + 1, h + 1);
      const changed = changeBounds && intersect(changeBounds, region);
      if (changed) {
        ctx.lineWidth = Math.round(2 * view.dpr);
        ctx.strokeStyle = "#f4ce86";
        ctx.setLineDash([6 * view.dpr, 4 * view.dpr]);
        ctx.strokeRect(x + (changed.x - region.x) * scale, y + (changed.y - region.y) * scale,
          changed.width * scale, changed.height * scale);
        ctx.setLineDash([]);
      }
      const evidence = healthFocus?.bounds && intersect(healthFocus.bounds,region);
      if (evidence) {
        const cx = x + (evidence.x - region.x) * scale, cy = y + (evidence.y - region.y) * scale;
        const ew = evidence.width * scale, eh = evidence.height * scale;
        ctx.strokeStyle = "#17201c";
        ctx.lineWidth = 4 * view.dpr;
        ctx.strokeRect(cx,cy,ew,eh);
        ctx.strokeStyle = "#f4ce86";
        ctx.lineWidth = 2 * view.dpr;
        ctx.strokeRect(cx,cy,ew,eh);
      }
      if (selecting && selection) {
        const outline = (r: Region, color: string) => {
          const visible = intersect(r, region);
          if (!visible) return;
          ctx.lineWidth = 2 * view.dpr;
          ctx.strokeStyle = color;
          ctx.strokeRect(x + (visible.x - region.x) * scale, y + (visible.y - region.y) * scale,
            visible.width * scale, visible.height * scale);
        };
        ctx.setLineDash([4 * view.dpr, 3 * view.dpr]);
        outline(selection, "#b2d9ff");
        if (result?.edits.length) outline(result.dest, "#ffd188");
        ctx.setLineDash([]);
      }
      if (cursor.current) {
        const marker = cursor.current;
        ctx.lineWidth = Math.max(1, Math.round(view.dpr));
        ctx.strokeStyle = "#fff0d0";
        ctx.strokeRect(x + (marker.x - region.x) * scale + .5,
          y + (marker.y - region.y) * scale + .5, scale - 1, scale - 1);
      }
    };
    draw();
  });

  function local(event: { clientX: number; clientY: number }, c: HTMLCanvasElement): Point {
    const rect = c.getBoundingClientRect();
    return { x: (event.clientX - rect.left) * c.width / rect.width,
      y: (event.clientY - rect.top) * c.height / rect.height };
  }

  function mark(point: Point | null) {
    if (cursor.current?.x === point?.x && cursor.current?.y === point?.y) return;
    cursor.current = point;
    onPoint(point);
    draw();
  }

  function paint(active: Extract<Active, { kind: "stroke" }>, point: Point) {
    for (const p of line(active.last ?? point, point)) {
      const offset = p.y * doc.width + p.x;
      if (active.edits.has(offset)) continue;
      active.edits.set(offset, { ...p, rgba: active.color });
      const ctx = source.current?.getContext("2d");
      if (!ctx) continue;
      const x = p.x - region.x, y = p.y - region.y;
      const [r, g, b, a] = active.color;
      ctx.clearRect(x, y, 1, 1);
      if (a) {
        ctx.fillStyle = "rgba(" + r + "," + g + "," + b + "," + (a / 255) + ")";
        ctx.fillRect(x, y, 1, 1);
      }
    }
    active.last = point;
    draw();
  }

  function down(event: Pointer<HTMLCanvasElement>) {
    if (gesture.current || (event.button !== 0 && event.button !== 1)) return;
    const p = local(event, event.currentTarget);
    const hit = pointAt(p, placement, region);
    if (event.button === 1 || tool === "hand") {
      event.preventDefault();
      event.currentTarget.setPointerCapture(event.pointerId);
      gesture.current = { id: event.pointerId, kind: "pan", start: p, origin: pan };
      setDragging(true);
      return;
    }
    if (!hit) return;
    if (selecting && !event.altKey && !busy) {
      event.currentTarget.focus({ preventScroll: true });
      event.currentTarget.setPointerCapture(event.pointerId);
      gesture.current = { id: event.pointerId, kind: "selection", start: hit };
      setDragging(true);
      choose(selectionBetween(hit, hit));
      return;
    }
    if (tool === "select" && !event.altKey) return;
    if (tool === "sample" || event.altKey) { onSample(rgbaAt(doc.rgba, doc.width, hit)); return; }
    if (!doc.writable || busy) return;
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    const active: Active = {
      id: event.pointerId, kind: "stroke", last: null,
      color: tool === "erase" ? [0, 0, 0, 0] : color, edits: new Map(),
    };
    gesture.current = active;
    onStroke(true);
    paint(active, hit);
    mark(hit);
  }

  function move(event: Pointer<HTMLCanvasElement>) {
    const active = gesture.current;
    const p = local(event, event.currentTarget);
    if (active?.id === event.pointerId && active.kind === "pan") {
      setPan({ x: active.origin.x + p.x - active.start.x, y: active.origin.y + p.y - active.start.y });
      return;
    }
    const hit = pointAt(p, placement, region);
    mark(hit);
    if (active?.kind === "selection" && active.id === event.pointerId && hit) {
      choose(selectionBetween(active.start, hit));
    }
    if (active?.kind === "stroke" && active.id === event.pointerId) {
      if (hit) paint(active, hit);
      else active.last = null;
    }
  }

  function end(event: Pointer<HTMLCanvasElement>, commit: boolean) {
    const active = gesture.current;
    if (!active || active.id !== event.pointerId) return;
    gesture.current = null;
    if (active.kind === "pan" || active.kind === "selection") { setDragging(false); return; }
    onStroke(false);
    if (commit && active.edits.size) {
      void onCommit([...active.edits.values()]).then(ok => { if (!ok) resetPreview(); });
    } else resetPreview();
  }

  function setLevel(direction: number, pointer?: Point) {
    const scale = placement.scale;
    const next = direction > 0 ? STEPS.find(value => value > scale) : STEPS.filter(value => value < scale).at(-1);
    if (!next) return;
    setZoom(next);
    if (pointer) {
      const x = pointer.x - (pointer.x - placement.x) * next / scale;
      const y = pointer.y - (pointer.y - placement.y) * next / scale;
      setPan({ x: x - (view.width - region.width * next) / 2,
        y: y - (view.height - region.height * next) / 2 });
    }
  }

  useEffect(() => {
    const el = canvas.current;
    if (!el) return;
    const wheel = (event: WheelEvent) => {
      if (gesture.current || !event.deltaY) return;
      event.preventDefault();
      setLevel(event.deltaY < 0 ? 1 : -1, local(event, el));
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  });

  return <>
    <div className="view-bar">
      <span className="view-label"><Icon name="image"/> <b>画布</b><span className="mono">{region.width} × {region.height}</span></span>
      <div className="view-actions">
        <button className="icon-btn" aria-label="缩小画布" title="缩小画布" onClick={() => setLevel(-1)} disabled={placement.scale <= 1}><Icon name="minus" size={15}/></button>
        <span className="zoom-value mono" title="设备像素与原图像素比例">{placement.scale}×</span>
        <button className="icon-btn" aria-label="放大画布" title="放大画布" onClick={() => setLevel(1)} disabled={placement.scale >= 128}><Icon name="plus" size={15}/></button>
        <button className="icon-btn" aria-label="适应画布" title="适应画布" onClick={() => { setZoom(null); setPan(zero); }}><Icon name="fit"/></button>
        <button className="icon-btn toggle" aria-label="像素网格" title="像素网格" aria-pressed={grid} onClick={() => setGrid(!grid)}><Icon name="grid"/></button>
      </div>
    </div>
    {selecting && <section className="precision-bar" aria-label="精确选区">
      <div className="precision-row"><strong>源选区</strong>
        {(["x", "y", "width", "height"] as const).map((key, i) => {
          const rect = selection ?? { x: region.x, y: region.y, width: 1, height: 1 };
          const offset = key === "x" || key === "y" ? region[key] : 0;
          const label = ["X", "Y", "W", "H"][i];
          return <label key={key}>{label}<input aria-label={"源选区 " + label} type="number"
            min={i < 2 ? 0 : 1} value={rect[key] - offset} disabled={busy}
            onChange={e => { if (e.target.value !== "") choose({ ...rect, [key]: e.target.valueAsNumber + offset }); }}/></label>;
        })}
        <button className="btn compact" disabled={busy} onClick={() => choose(region)}>全选</button>
        {selection && <button className="btn compact" onClick={() => setSelection(null)}>取消选区</button>}
      </div>
      {selection && <div className="precision-row"><strong>目标</strong>
        {(["x", "y"] as const).map(key => <label key={key}>{key.toUpperCase()}
          <input type="number" aria-label={"目标 " + key.toUpperCase()} disabled={busy} value={target[key] - region[key]}
            onChange={e => { if (e.target.value !== "") setTarget({ ...target, [key]: e.target.valueAsNumber + region[key] }); }}/></label>)}
        <select aria-label="选区变换" value={turn} disabled={busy} onChange={e => setTurn(e.target.value as Turn)}>
          <option value="none">平移 / 复制</option><option value="horizontal">水平翻转</option>
          <option value="vertical">垂直翻转</option><option value="clockwise">顺时针 90°</option>
        </select>
        <label><input type="checkbox" checked={copyArea} disabled={busy} onChange={e => setCopyArea(e.target.checked)}/>保留原图块</label>
        <label><input type="checkbox" checked={clip} disabled={busy} onChange={e => setClip(e.target.checked)}/>允许裁剪</label>
        <button className="btn primary compact" disabled={busy || !result?.edits.length} onClick={() => {
          if (result?.edits.length && onTransform) void onTransform(result.edits).then(ok => { if (ok) setSelection(null); });
        }}>应用变换</button>
      </div>}
      <small role="status">{result?.error || [result?.edits.length ? "琥珀框为预览，尚未应用。"
        : "拖拽选区或输入坐标；画布聚焦时方向键移动目标一像素。", selectionNote].filter(Boolean).join(" ")}</small>
    </section>}
    <div ref={stage} className="pixel-stage">
      <canvas ref={canvas} width={view.width} height={view.height} tabIndex={0}
        className={"pixel-canvas is-" + tool + (dragging ? " dragging" : "")}
        aria-label="像素画布。箭头键移动像素选择，空格修改当前像素。"
        onPointerDown={down} onPointerMove={move} onPointerUp={event => end(event, true)}
        onPointerCancel={event => end(event, false)} onLostPointerCapture={event => end(event, false)}
        onPointerLeave={() => { if (!gesture.current) mark(null); }}
        onKeyDown={event => {
          const delta: Record<string, Point> = { ArrowLeft: { x: -1, y: 0 },
            ArrowRight: { x: 1, y: 0 }, ArrowUp: { x: 0, y: -1 }, ArrowDown: { x: 0, y: 1 } };
          if (event.key in delta) {
            event.preventDefault();
            if (selecting && selection && !busy && !gesture.current) {
              const step = delta[event.key];
              setTarget(value => ({ x: value.x + step.x, y: value.y + step.y }));
              return;
            }
            const point = cursor.current ?? { x: region.x, y: region.y };
            const step = delta[event.key];
            mark({ x: Math.min(region.x + region.width - 1, Math.max(region.x, point.x + step.x)),
              y: Math.min(region.y + region.height - 1, Math.max(region.y, point.y + step.y)) });
          } else if (event.code === "Space" && !event.repeat && cursor.current) {
            event.preventDefault();
            if (tool === "sample") onSample(rgbaAt(doc.rgba, doc.width, cursor.current));
            else if (tool !== "hand" && tool !== "select" && doc.writable && !busy) {
              void onCommit([{ ...cursor.current, rgba: tool === "erase" ? [0, 0, 0, 0] : color }]);
            }
          }
        }}/>
      <span className="stage-caption">PNG<span>·</span>最近邻</span>
    </div>
  </>;
}
