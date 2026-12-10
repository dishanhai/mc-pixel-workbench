import { useEffect, useRef, useState } from "react";
import type { Snapshot, TimelineAction } from "./api.ts";
import { PreviewTile } from "./PixelCanvas.tsx";
import { Icon } from "./icons.tsx";
import { parseTicks, sourceRegion } from "./timeline-clock.ts";

export function TimelinePane({ doc, selected, playhead, playing, source, busy, select, play, editSource, edit, save, append }: {
  doc: Snapshot; selected: number; playhead: number; playing: boolean; source: number; busy: boolean;
  select: (step: number) => void; play: () => void; editSource: (source: number) => void;
  edit: (action: TimelineAction, pick?: number) => void; save: () => void; append: (at: number) => void;
}) {
  const animation = doc.animation!;
  const timeline = doc.timeline;
  const frame = animation.frames[selected];
  const [insert, setInsert] = useState("0");
  const [ticks, setTicks] = useState("");
  const [page, setPage] = useState(0);
  const dragFrom = useRef<number | null>(null);
  const override = timeline?.overrides[selected];
  const chosen = timeline?.stepKeys[selected];
  useEffect(() => { setTicks(override == null ? "" : String(override)); }, [chosen, override]);
  const physical = doc.width / animation.frameWidth * (doc.height / animation.frameHeight);
  const parsedTicks = parseTicks(ticks);
  const canInsert = /^\d+$/.test(insert) && Number(insert) < physical && Number(insert) >= 0 && animation.frames.length < 4096;
  const uses = frame ? animation.frames.filter(item => item.index === frame.index).length : 0;
  const pageSize = 48;
  const pageCount = Math.ceil(animation.frames.length / pageSize);
  const pageIndex = Math.min(page, pageCount - 1);
  useEffect(() => { setPage(Math.floor(selected / pageSize)); }, [selected]);
  const canEdit = Boolean(timeline && !busy && frame);
  return <div className="timeline animation-editor" aria-label="动画时间轴">
    <header>
      <button className="icon-btn toggle" aria-label={playing ? "暂停动画预览" : "播放动画预览"} aria-pressed={playing}
        disabled={busy || animation.frames.length < 2} onClick={play}><Icon name={playing ? "pause" : "play"}/></button>
      <div><strong>动画时间轴</strong><small>{animation.frames.length} 步 · {physical} 源帧 · {animation.interpolate ? "保留插值设置，预览不插值" : "按帧预览"}</small></div>
      {timeline?.dirty && <span className="timeline-draft" role="status">时序未保存</span>}
      <button className="btn compact" aria-pressed={source < 0} disabled={busy} onClick={() => editSource(-1)}>编辑整图</button>
    </header>
    <div className="frame-strip">
      {animation.frames.slice(pageIndex * pageSize, (pageIndex + 1) * pageSize).map((item, offset) => { const index = pageIndex * pageSize + offset; return <div className="frame-cell" key={timeline?.stepKeys[index] ?? index}
        onDragOver={event => { if (dragFrom.current != null && !busy) event.preventDefault(); }}
        onDrop={event => {
          event.preventDefault();
          const from = dragFrom.current;
          dragFrom.current = null;
          if (from != null && from !== index && !busy) edit({ kind: "move", step: from, to: index });
        }}>
        <button className={"frame" + (playing && playhead === index ? " playing" : "")} disabled={busy}
          aria-label={`播放步 ${index + 1}，源帧 F${item.index}，${item.time} tick`}
          aria-pressed={selected === index} onClick={() => select(index)}
          onKeyDown={event => {
            if (!event.altKey || !timeline) return;
            const dest = index + (event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0);
            if (dest !== index && dest >= 0 && dest < animation.frames.length) {
              event.preventDefault();
              edit({ kind: "move", step: index, to: dest });
            }
          }}>
          <span className="preview-box"><PreviewTile doc={doc} region={sourceRegion(doc.width, doc.height, animation, item.index)} size={26} label="源帧缩略图"/></span>
          <span><b>{String(index + 1).padStart(2, "0")}</b><small>F{item.index} · {item.time}t</small></span>
        </button>
        {timeline && <span className="frame-grip" title="拖动排序，也可使用 Alt+方向键" aria-hidden="true"
          draggable={!busy} onDragStart={event => { dragFrom.current = index; event.dataTransfer.setData("text/plain", String(index)); event.dataTransfer.effectAllowed = "move"; }}
          onDragEnd={() => { dragFrom.current = null; }}>⠿</span>}
      </div>; })}
    </div>
    {pageCount > 1 && <div className="timeline-tools">
      <button className="btn compact" disabled={pageIndex === 0} onClick={() => setPage(pageIndex - 1)}>上页</button>
      <span className="timeline-caption">{pageIndex + 1} / {pageCount}</span>
      <button className="btn compact" disabled={pageIndex + 1 >= pageCount} onClick={() => setPage(pageIndex + 1)}>下页</button>
    </div>}
    {frame && <div className="timeline-tools">
      <button className="btn compact" disabled={busy} onClick={() => editSource(frame.index)}>编辑源帧 F{frame.index}</button>
      <span className="timeline-caption">{uses > 1 ? `F${frame.index} 在 ${uses} 个播放步共用；改像素会同步影响这些步。` : `画布：${source < 0 ? "整图" : "F" + source}`}</span>
    </div>}
    {timeline && frame && <>
      <div className="timeline-tools">
        <label>时长 <input aria-label="当前播放步时长" value={ticks} inputMode="numeric" maxLength={10}
          placeholder={String(timeline.defaultTicks)} disabled={!canEdit}
          onChange={event => setTicks(event.target.value)} onKeyDown={event => {
            if (event.key === "Enter" && canEdit && parsedTicks !== undefined) edit({ kind: "time", step: selected, ticks: parsedTicks });
          }}/></label>
        <button className="btn compact" disabled={!canEdit || parsedTicks === undefined || parsedTicks === override} onClick={() => edit({ kind: "time", step: selected, ticks: parsedTicks! })}>设定 tick</button>
        <button className="btn compact" disabled={!canEdit || override == null} onClick={() => edit({ kind: "time", step: selected, ticks: null })}>继承默认</button>
        <button className="btn compact" disabled={!canEdit || selected === 0} onClick={() => edit({ kind: "move", step: selected, to: selected - 1 })}>左移</button>
        <button className="btn compact" disabled={!canEdit || selected === animation.frames.length - 1} onClick={() => edit({ kind: "move", step: selected, to: selected + 1 })}>右移</button>
        <button className="btn compact" disabled={!canEdit || animation.frames.length >= 4096} onClick={() => edit({ kind: "duplicate", step: selected }, selected + 1)}>复制播放步</button>
        <button className="btn compact" disabled={!canEdit || animation.frames.length <= 1} onClick={() => edit({ kind: "remove", step: selected }, selected)}>移除播放步</button>
      </div>
      <div className="timeline-tools">
        <label>现有源帧 F<input aria-label="要插入的现有源帧编号" inputMode="numeric" maxLength={4} value={insert}
          disabled={!canEdit} onChange={event => setInsert(event.target.value)}/></label>
        <button className="btn compact" disabled={!canEdit || !canInsert} onClick={() => edit({ kind: "insert", at: selected + 1, source: Number(insert) }, selected + 1)}>插入到选中步后</button>
        {timeline.canAppend && <button className="btn compact" disabled={!canEdit || physical >= 4096 || animation.frames.length >= 4096}
          onClick={() => append(selected + 1)}>加空帧并另存</button>}
        <button className="btn compact" disabled={!canEdit || !timeline.dirty} onClick={() => edit({ kind: "reset" }, 0)}>撤回时序草稿</button>
        <button className="btn primary compact" disabled={!canEdit || !timeline.dirty} onClick={save}>保存时序</button>
      </div>
    </>}
  </div>;
}
