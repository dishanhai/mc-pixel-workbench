import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { api, normalizeFailure } from "./api.ts";
import type { PaletteAction, PaletteSummary, Project, ProjectPalette, RGBA, Snapshot } from "./api.ts";
import {
  moveId, PALETTE_PAGE_SIZE, paletteContext, paletteQueryKey,
  parseHex, pickHit, retainSwatchOrder, rgbaHex,
} from "./palette-state.ts";
import { Icon } from "./icons.tsx";

type Item = { id: string; rgba: string; name?: string | null; count?: number };
type FocusSwatch = { id: string };
type Tab = "project" | "texture";
type Stats = { key: string; orderKey: string; summary: PaletteSummary | null; error: string | null };

function Swatch({ item, selected, disabled, tabIndex, onPick, onFocus }: {
  item: Item; selected: boolean; disabled: boolean; tabIndex: number;
  onPick: (color: RGBA) => void; onFocus: () => void;
}) {
  const press = useRef<number | null>(null);
  const releasedInside = useRef(false);
  const rgba = parseHex(item.rgba);
  const base = [item.name, item.rgba, rgba && "Alpha " + rgba[3] + "/255",
    item.count === undefined ? "" : item.count + " 像素"].filter(Boolean).join(" · ");
  const label = disabled && rgba && rgba[3] !== 255 ? base + " · 当前 RGB 材质不能写入此透明度" : base;
  return <button className="swatch checker" type="button" aria-label={label} title={label}
    data-swatch-id={item.id} aria-pressed={selected} tabIndex={tabIndex} disabled={disabled || !rgba}
    onFocus={onFocus} onPointerDown={event => {
      press.current = event.button === 0 ? event.pointerId : null;
      releasedInside.current = false;
    }} onPointerUp={event => {
      releasedInside.current = press.current === event.pointerId &&
        pickHit(event.currentTarget.getBoundingClientRect(), event.clientX, event.clientY);
      press.current = null;
    }} onPointerCancel={() => { press.current = null; releasedInside.current = false; }}
    onClick={event => {
      if (rgba && (event.detail === 0 || releasedInside.current)) onPick(rgba);
      releasedInside.current = false;
    }}>
    <span className="swatch-ink" style={{ backgroundColor: item.rgba }}/>
    {selected && <span className="swatch-check" aria-hidden="true">✓</span>}
  </button>;
}

function SwatchGrid({ items, label, selected, disabled, alphaWritable, focus, onPick }: {
  items: Item[]; label: string; selected: string; disabled: boolean; alphaWritable: boolean;
  focus?: FocusSwatch; onPick: (color: RGBA) => void;
}) {
  const grid = useRef<HTMLDivElement>(null);
  const [focusedId, setFocusedId] = useState("");
  const allowed = (item: Item) => !disabled && (alphaWritable || item.rgba.endsWith("FF"));
  const tabId = items.find(item => item.id === focusedId && allowed(item))?.id ??
    items.find(item => item.rgba === selected && allowed(item))?.id ??
    items.find(allowed)?.id;
  useEffect(() => {
    if (!focus || disabled) return;
    const item = [...(grid.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])]
      .find(button => button.dataset.swatchId === focus.id && !button.disabled);
    item?.focus();
  }, [focus, disabled]);

  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
    const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>("button")];
    const current = buttons.findIndex(button => button === event.target);
    if (current < 0) return;
    const stride = buttons.findIndex(button => button.offsetTop !== buttons[0].offsetTop);
    const direction = event.key === "ArrowLeft" || event.key === "ArrowUp" || event.key === "End" ? -1 : 1;
    const distance = event.key === "ArrowUp" || event.key === "ArrowDown" ? Math.max(1, stride < 0 ? buttons.length : stride) : 1;
    let index = event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : current + direction * distance;
    while (buttons[index]?.disabled) index += direction * distance;
    event.preventDefault();
    buttons[index]?.focus();
  }

  return <div className="palette-grid" ref={grid} role="group" aria-label={label} onKeyDown={navigate}>
    {items.map(item => <Swatch key={item.id} item={item} selected={item.rgba === selected}
      disabled={!allowed(item)} tabIndex={item.id === tabId ? 0 : -1} onFocus={() => setFocusedId(item.id)} onPick={onPick}/>)}
  </div>;
}

export function PalettePane({ project, doc, source, color, defaults, recent, visible, busy, onPick }: {
  project: Project; doc: Snapshot | null; source: number; color: RGBA; defaults: RGBA[]; recent: string[];
  visible: boolean; busy: boolean; onPick: (rgba: RGBA) => void;
}) {
  const [tab, setTab] = useState<Tab>(project.projectPalette ? "project" : "texture");
  const [sheetAsset, setSheetAsset] = useState("");
  const [paging, setPaging] = useState({ context: "", offset: 0 });
  const [stats, setStats] = useState<Stats | null>(null);
  const [saved, setSaved] = useState<ProjectPalette | null>(null);
  const [loadError, setLoadError] = useState("");
  const [projectReads, reloadProject] = useState(0);
  const [statReads, reloadStats] = useState(0);
  const [writeBusy, setWriteBusy] = useState(false);
  const writing = useRef(false);
  const [groupId, setGroupId] = useState<string>();
  const [managing, setManaging] = useState(false);
  const [form, setForm] = useState<"add" | "rename" | null>(null);
  const [groupName, setGroupName] = useState("");
  const [hexInput, setHexInput] = useState<string | null>(null);
  const [hexError, setHexError] = useState("");
  const [feedback, setFeedback] = useState("");
  const [focusSwatch, setFocusSwatch] = useState<FocusSwatch>();
  const alphaWritable = doc?.alphaWritable !== false;
  const hex = rgbaHex(color);
  const selectedGroup = saved?.groups.find(group => group.id === groupId) ?? saved?.groups[0];
  const selectedSwatch = selectedGroup?.swatches.find(swatch => swatch.rgba === hex);
  const showSheet = !!doc && sheetAsset === doc.assetId;
  const scope = doc?.animation && source >= 0 && !showSheet ? { kind: "frame" as const, frameIndex: source } : { kind: "source_sheet" as const };
  const context = doc ? paletteContext(project.sessionId, doc.assetId, scope) : "";
  const offset = paging.context === context ? paging.offset : 0;
  const orderKey = JSON.stringify([context, offset]);
  const key = doc ? paletteQueryKey(context, doc.revision, offset) : "";
  const current = stats?.key === key ? stats.summary : null;
  const stale = !current && stats?.orderKey === orderKey ? stats.summary : null;
  const statError = stats?.key === key ? stats.error : null;

  useEffect(() => {
    if (!project.projectPalette) return;
    let live = true;
    void api.projectPalette(project.sessionId).then(value => {
      if (live) { setSaved(value); setLoadError(""); }
    }).catch(error => {
      if (live) setLoadError(paletteFailure(error));
    });
    return () => { live = false; };
  }, [project.projectPalette, project.sessionId, projectReads]);

  useEffect(() => {
    if (!doc || !visible || tab !== "texture") return;
    let live = true;
    void api.texturePalette(project.sessionId, doc, scope, offset).then(data => {
      if (!live) return;
      setStats(previous => ({
        key, orderKey, error: null, summary: {
          ...data,
          colors: retainSwatchOrder(previous?.orderKey === orderKey ? previous.summary?.colors ?? [] : [], data.colors),
        },
      }));
    }).catch(error => {
      if (live) setStats({ key, orderKey, summary: null, error: paletteFailure(error) });
    });
    return () => { live = false; };
    // The key includes session, asset, revision, scope and offset. The animation clock never changes it.
  }, [key, visible, tab, statReads]);

  function selectColor(next: RGBA) {
    if (busy || (!alphaWritable && next[3] !== 255)) return;
    setHexInput(null);
    setHexError("");
    onPick(next);
  }

  function acceptHex() {
    if (hexInput === null || busy) return;
    const next = parseHex(hexInput);
    if (!next) { setHexError("请输入 #RRGGBB 或 #RRGGBBAA。"); return; }
    if (!alphaWritable && next[3] !== 255) { setHexError("当前 RGB 材质不支持这个透明度。"); return; }
    selectColor(next);
  }

  async function changePalette(action: PaletteAction) {
    if (!saved || !project.projectPalette || busy || writing.current) return null;
    writing.current = true;
    setWriteBusy(true);
    setFeedback("");
    try {
      const result = await api.updatePalette(project.sessionId, saved.revision, action);
      setSaved(result);
      setLoadError("");
      if (result.groupId) setGroupId(result.groupId);
      return result;
    } catch (error) {
      setLoadError(paletteFailure(error));
      return null;
    } finally {
      writing.current = false;
      setWriteBusy(false);
    }
  }

  function collect() {
    if (!saved || loadError || !color[3] || busy || writing.current) return;
    if (selectedSwatch) {
      setTab("project");
      setFocusSwatch({ id: selectedSwatch.id });
      setFeedback("此颜色已在「" + selectedGroup!.name + "」。");
      return;
    }
    void changePalette({ kind: "addSwatch", groupId: selectedGroup?.id, rgba: hex }).then(result => {
      if (result) setFeedback("已收藏到「" +
        (result.groups.find(group => group.id === result.groupId)?.name ?? selectedGroup?.name ?? "常用") + "」。");
    });
  }

  function editGroup(kind: "add" | "rename") {
    setForm(kind);
    setGroupName(kind === "rename" ? selectedGroup?.name ?? "" : "");
  }

  function saveGroup() {
    const name = groupName.trim();
    if (!form || !name) return;
    if (form === "rename" && name === selectedGroup?.name) { setForm(null); return; }
    const action: PaletteAction = form === "rename" && selectedGroup
      ? { kind: "renameGroup", groupId: selectedGroup.id, name }
      : { kind: "createGroup", name };
    void changePalette(action).then(result => { if (result) setForm(null); });
  }

  function reorder(target: "groups" | "swatches", distance: -1 | 1) {
    if (!selectedGroup || !saved) return;
    const list = target === "groups" ? saved.groups : selectedGroup.swatches;
    const id = target === "groups" ? selectedGroup.id : selectedSwatch?.id;
    if (!id) return;
    const original = list.map(item => item.id);
    const ids = moveId(original, id, distance);
    if (ids === original) return;
    void changePalette(target === "groups" ? { kind: "reorderGroups", ids }
      : { kind: "reorderSwatches", groupId: selectedGroup.id, ids });
  }

  const statsShown = current ?? stale;
  const selectedGroupIndex = selectedGroup && saved ? saved.groups.indexOf(selectedGroup) : -1;
  const selectedSwatchIndex = selectedGroup && selectedSwatch ? selectedGroup.swatches.indexOf(selectedSwatch) : -1;
  const disabledWrite = busy || writeBusy || !!loadError || !saved;

  return <section className="inspect-pane palette-pane" aria-label="颜色面板">
    <div className="pane-label palette-header">
      <h3>画笔颜色</h3><span className="palette-current checker" title={hex}><span style={{ backgroundColor: hex }}/></span>
    </div>
    <div className="palette-hex">
      <input className="mono" value={hexInput ?? hex} aria-label="画笔十六进制色值"
        aria-invalid={!!hexError} spellCheck={false} maxLength={9} disabled={busy}
        onChange={event => { setHexInput(event.currentTarget.value); setHexError(""); }}
        onBlur={() => { setHexInput(null); setHexError(""); }}
        onKeyDown={event => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Enter") { event.preventDefault(); acceptHex(); }
          if (event.key === "Escape") { setHexInput(null); setHexError(""); }
        }}/>
      <span className="mono" title="原始 8 位 Alpha 值">A {color[3]}/255</span>
    </div>
    {hexError && <p className="palette-notice" role="alert">{hexError}</p>}
    <label className="alpha"><span>不透明度</span><span className="mono">{Math.round(color[3] * 100 / 255)}%</span>
      <input aria-label="不透明度" type="range" min="0" max="255" disabled={!alphaWritable || busy} value={color[3]}
        onChange={event => selectColor([color[0], color[1], color[2], Number(event.currentTarget.value)])}/>
    </label>
    {!alphaWritable && <p className="quiet small">当前为 RGB 材质，不写入透明像素。</p>}

    <div className="palette-tabs" role="group" aria-label="色板来源">
      <button className="btn compact" type="button" aria-pressed={tab === "project"} onClick={() => setTab("project")}>项目色板</button>
      <button className="btn compact" type="button" aria-pressed={tab === "texture"} onClick={() => setTab("texture")}>本图用色</button>
    </div>

    {tab === "project" && <div className="palette-page" aria-label="项目色板内容">
      {!project.projectPalette ? <p className="quiet small">打开工作区后才可收藏项目色。独立 PNG 不创建色板。</p> :
        !saved && !loadError ? <p className="quiet small" role="status">读取项目色板…</p> :
        saved && <>
          <div className="palette-row">
            {selectedGroup ? <select aria-label="色板分组" value={selectedGroup.id}
              onChange={event => { setGroupId(event.currentTarget.value); setForm(null); setFeedback(""); setFocusSwatch(undefined); }}>
              {saved.groups.map(group => <option key={group.id} value={group.id}>{group.name}</option>)}
            </select> : <span className="quiet small">还没有收藏色</span>}
            <button className="btn compact" type="button" aria-expanded={managing} onClick={() => setManaging(!managing)}>管理色板</button>
          </div>
          {selectedGroup?.swatches.length ? <SwatchGrid items={selectedGroup.swatches} label="收藏颜色" selected={hex}
            disabled={busy} alphaWritable={alphaWritable} focus={focusSwatch} onPick={selectColor}/> : <>
            <p className="palette-caption">内置快选</p>
            <SwatchGrid items={defaults.map(rgbaHex).map(rgba => ({ id: rgba, rgba }))} label="内置颜色"
              selected={hex} disabled={busy} alphaWritable={alphaWritable} onPick={selectColor}/>
          </>}
          {managing && <div className="palette-manage">
            <div className="palette-row">
              <button className="btn compact" type="button" disabled={disabledWrite} onClick={() => editGroup("add")}>新建分组</button>
              {selectedGroup && <button className="btn compact" type="button" disabled={disabledWrite} onClick={() => editGroup("rename")}>重命名</button>}
            </div>
            {form && <form className="palette-row" onSubmit={event => { event.preventDefault(); saveGroup(); }}>
              <input aria-label={form === "add" ? "新分组名称" : "分组新名称"} autoFocus value={groupName} maxLength={64}
                onChange={event => setGroupName(event.currentTarget.value)}
                onKeyDown={event => { if (event.key === "Escape") setForm(null); }}/>
              <button type="submit" className="btn compact" disabled={disabledWrite || !groupName.trim()}>确定</button>
              <button type="button" className="icon-btn" aria-label="取消编辑分组" onClick={() => setForm(null)}><Icon name="close" size={13}/></button>
            </form>}
            {selectedGroup && <div className="palette-order">
              <span>分组顺序</span>
              <button className="btn compact" type="button" aria-label="分组上移" disabled={disabledWrite || selectedGroupIndex <= 0} onClick={() => reorder("groups", -1)}>↑</button>
              <button className="btn compact" type="button" aria-label="分组下移" disabled={disabledWrite || selectedGroupIndex >= saved.groups.length - 1} onClick={() => reorder("groups", 1)}>↓</button>
              <span>选中色顺序</span>
              <button className="btn compact" type="button" aria-label="选中色上移" disabled={disabledWrite || selectedSwatchIndex <= 0} onClick={() => reorder("swatches", -1)}>↑</button>
              <button className="btn compact" type="button" aria-label="选中色下移" disabled={disabledWrite || selectedSwatchIndex < 0 || selectedSwatchIndex >= selectedGroup.swatches.length - 1} onClick={() => reorder("swatches", 1)}>↓</button>
            </div>}
            <p className="quiet small">仅此电脑的当前工作区。不写入资源包。</p>
          </div>}
        </>}
    </div>}

    {tab === "texture" && <div className="palette-page" aria-label="本图用色内容">
      {!doc ? <p className="quiet small">打开一张材质查看用色。</p> : <>
        {doc.animation && source >= 0 ? <label className="palette-scope">
          <select aria-label="统计范围" value={showSheet ? "sheet" : "frame"}
            onChange={event => setSheetAsset(event.currentTarget.value === "sheet" ? doc.assetId : "")}>
            <option value="frame">当前源帧 {source}</option>
            <option value="sheet">整张源图（含未播放帧）</option>
          </select>
        </label> : <p className="palette-caption">{doc.animation ? "整张源图（含未播放帧）" : "整张源图"}</p>}
        {statError ? <div className="palette-error" role="alert"><span>{statError}</span>
          <button className="btn compact" type="button" onClick={() => reloadStats(count => count + 1)}>重试</button></div> : <>
          {!current && <p className="quiet small" role="status">{stale ? "更新用色…" : "读取用色…"}</p>}
          {statsShown && <>
            <p className="palette-caption mono">{statsShown.distinctVisibleColors} 种颜色 · {statsShown.transparentPixels} 透明像素</p>
            {statsShown.colors.length > 0 ? <SwatchGrid items={statsShown.colors.map(entry => ({ id: entry.rgba, ...entry }))}
              label="源图颜色" selected={hex} disabled={!current || busy} alphaWritable={alphaWritable} onPick={selectColor}/>
              : offset === 0 && <p className="quiet small">没有可选的非全透明颜色。</p>}
            {(offset > 0 || statsShown.distinctVisibleColors > PALETTE_PAGE_SIZE) && <div className="palette-row palette-pagination">
              <button className="btn compact" type="button" aria-label="上页用色" disabled={!current || offset === 0}
                onClick={() => setPaging({ context, offset: offset - PALETTE_PAGE_SIZE })}>‹</button>
              <span className="mono">{1 + offset / PALETTE_PAGE_SIZE} / {Math.max(1, Math.ceil(statsShown.distinctVisibleColors / PALETTE_PAGE_SIZE))}</span>
              <button className="btn compact" type="button" aria-label="下页用色"
                disabled={!current || offset + PALETTE_PAGE_SIZE >= statsShown.distinctVisibleColors}
                onClick={() => setPaging({ context, offset: offset + PALETTE_PAGE_SIZE })}>›</button>
            </div>}
          </>}
        </>}
      </>}
    </div>}

    {project.projectPalette && <div className="palette-row palette-save">
      <button className="btn compact palette-collect" type="button" disabled={disabledWrite || color[3] === 0} onClick={collect}
        title={color[3] === 0 ? "全透明不是可收藏的颜色" : "到「" + (selectedGroup?.name ?? "常用") + "」"}>
        <Icon name="plus" size={13}/> {selectedSwatch ? "定位收藏色" : "收藏当前色"}
      </button>
      <span className="quiet small" title={selectedGroup?.name}>{writeBusy ? "保存中…" : color[3] ? selectedGroup?.name ?? "常用" : "全透明"}</span>
    </div>}
    {loadError && <div className="palette-error" role="alert"><span>{loadError}</span>
      <button className="btn compact" type="button" disabled={busy || writeBusy} onClick={() => reloadProject(count => count + 1)}>重新读取</button></div>}
    {feedback && <p className="quiet small" role="status">{feedback}</p>}
    {recent.length > 0 && <div className="palette-recent">
      <p className="palette-caption">最近用色</p>
      <SwatchGrid items={recent.map(rgba => ({ id: rgba, rgba }))} label="最近实际画过的颜色"
        selected={hex} disabled={busy} alphaWritable={alphaWritable} onPick={selectColor}/>
    </div>}
  </section>;
}

function paletteFailure(error: unknown) {
  const failure = normalizeFailure(error);
  return failure.code === "PALETTE_CONFLICT" ? "色板已在外部变更，未覆盖。请重新读取后再操作。" : failure.message;
}
