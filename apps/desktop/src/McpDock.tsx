import { useEffect, useState } from "react";
import type { McpActivity, McpState, Proposal, ProposalDetail, RGBA, Snapshot } from "./api.ts";
import type { CandidateFrame } from "./mcp-preview.ts";
import { EMPTY_RECEIPTS, matchesCandidate, receiptDetail, receiptLabel, receiveReceipts, toggleReceiptFollow } from "./mcp-preview.ts";
import "./receipt-motion.css";
import { Icon } from "./icons.tsx";

const names: Record<Proposal["state"], string> = {
  proposal: "待审", draft: "已采纳 · 未保存", rejected: "已拒绝", stale: "已过期", saved: "已保存",
};

function Color({ value }: { value: RGBA }) {
  const [r, g, b, a] = value;
  return <span className="pixel-color" title={value.join(", ")} aria-label={"RGBA " + value.join(", ")}>
    <span style={{ backgroundColor: "rgba(" + [r, g, b, a / 255].join(",") + ")" }}/>
  </span>;
}

function Receipt({ activity, onFocus, busy }: { activity: McpActivity; busy: boolean; onFocus: (assetId: string) => void }) {
  return <div className="mcp-receipt">
    <div><strong>{receiptLabel(activity)}</strong> <small>{activity.actor === "user" ? "你" : "MCP 客户端"} · #{activity.sequence}</small></div>
    {activity.assetId && <div className="mcp-receipt-path">{activity.assetId}</div>}
    <p className="mcp-box">{receiptDetail(activity)}</p>
    {activity.assetId && <button className="btn compact" disabled={busy}
      onClick={() => onFocus(activity.assetId!)}>打开活动材质</button>}
  </div>;
}

export function McpDock({ state, detail, doc, workspace, busy, visible = true, frames, previewFrame, onClose, onToggle, onSelect, onFocus, onPreview, onApply, onReject }: {
  state: McpState;
  detail: ProposalDetail | null;
  doc: Snapshot | null;
  workspace: boolean;
  busy: boolean;
  visible?: boolean;
  frames: CandidateFrame[];
  previewFrame: number | null;
  onClose: () => void;
  onToggle: () => void;
  onSelect: (proposalId: string) => void;
  onFocus: (assetId: string) => void;
  onPreview: (frame: number | null) => void;
  onApply: () => void;
  onReject: () => void;
}) {
  const current = detail && state.proposals.find(p => p.proposalId === detail.proposal.proposalId);
  const isCurrentAsset = current && doc?.assetId === current.assetId;
  const matches = matchesCandidate(doc,current);
  const pending = current?.state === "proposal";
  const candidates = [...state.proposals].reverse();
  const [view,setView] = useState(EMPTY_RECEIPTS);
  const incoming = state.activity;
  useEffect(() => {
    // An IPC failure isn't a verified link reset. Preserve the same-session visual snapshot until the next actual receipt window.
    if (visible && (incoming?.length || !state.error)) setView(old => receiveReceipts(old,incoming ?? []));
  }, [incoming,state.error,visible]);
  if (!visible) return null;
  const activity = incoming ?? [];
  const now = activity[0], previous = view.latest[0];
  const sameSession = now ? now.sessionId === previous?.sessionId : Boolean(state.error && previous);
  const visibleReceipts = sameSession ? view.frozen ?? view.latest : activity;
  const paused = sameSession && view.frozen !== null;
  const omitted = sameSession ? view.omitted : 0;
  const pinned = sameSession ? view.pinned : null;
  const recent = visibleReceipts.slice(0,8);
  const receiptKey = (item: McpActivity) => item.sessionId + ":" + item.sequence;
  const displayedReceipt = pinned ?? recent[0];
  const outsideWindow = !!pinned && !visibleReceipts.some(item => item.sequence === pinned.sequence);
  const proposalSave = current && activity.find(item => item.proposalId === current.proposalId && item.kind === "source_save");
  const proposalAdopt = current && activity.find(item => item.proposalId === current.proposalId && item.kind === "adopt");
  const proposalReject = current && activity.find(item => item.proposalId === current.proposalId && item.kind === "reject");
  return <section className="mcp-dock" aria-label="MCP 桌面联动">
    <header className="mcp-head">
      <span className="kicker">MCP / REVIEW</span>
      <h2>候选变更</h2>
      <span className="mcp-state">{state.error ? "连接不可用" : state.seenCli ? "曾收到客户端连接探测" :
        state.listening ? "本机入口已开启" : state.enabled ? "联动初始化中" : "尚未启用"}</span>
      <button className="btn compact" onClick={onToggle} disabled={!workspace || busy}>
        {state.enabled ? "关闭联动" : "开启本机联动"}
      </button>
      <button className="icon-btn" onClick={onClose} title="收起候选栏" aria-label="收起 MCP 候选栏"><Icon name="close"/></button>
    </header>
    {(recent.length > 0 || state.enabled) && <details className="mcp-activity">
      <summary className="mcp-follow-summary" data-receipt-sequence={recent[0]?.sequence}
        data-receipt-head={view.latest[0]?.sequence}>
        <span>最近活动{paused && " · 已暂停"}</span>
        {recent[0] ? <><strong>{receiptLabel(recent[0])}</strong>
          <small title={recent[0].assetId ?? undefined}>{recent[0].assetId?.split("/").at(-1) ?? "无材质对象"}</small></>
          : <small>尚无已确认回执</small>}
      </summary>
      <section className="mcp-activity-detail" aria-label="MCP 活动回执">
        <div className="mcp-follow">
          <button className="btn compact" disabled={!recent.length || Boolean(state.error)} onClick={() => setView(toggleReceiptFollow)}>
            {paused ? "继续跟随" : "暂停跟随"}</button>
          {pinned && <button className="btn compact" onClick={() => setView(old => ({...old,pinned:null}))}>查看最新回执</button>}
          <span>{state.error ? "连接状态未确认 · 以下为上次收到的回执" : paused ? "仅暂停显示；任务、候选和保存不受影响。" : "仅显示已确认回执，不代表模型正在运行。"}</span>
        </div>
        {omitted > 0 && <p className="mcp-gap" role="status">有 {omitted} 条回执已超出近期保留范围。</p>}
        <div className="mcp-activity-choices" role="group" aria-label="近期操作">
          {recent.map(item => <button key={receiptKey(item)} className="btn compact"
            aria-pressed={displayedReceipt ? receiptKey(item) === receiptKey(displayedReceipt) : false}
            onClick={() => setView(old => ({...old,pinned:item}))}>#{item.sequence} {receiptLabel(item)}</button>)}
        </div>
        {outsideWindow && <p className="mcp-box">保留的是已选回执，不在当前近期窗口内。</p>}
        {displayedReceipt && <Receipt activity={displayedReceipt} busy={busy} onFocus={onFocus}/>}
      </section>
    </details>}
    {state.error && <p className="mcp-explain" role="alert">{state.error}</p>}
    {!workspace ? <p className="mcp-explain">先打开资源目录，再授权同一个工作区。</p> :
      !state.enabled ? <p className="mcp-explain">开启后，本机 MCP 可查看当前工作区并提交候选。只有你能在工作台采纳和保存。</p> :
      !candidates.length ? <p className="mcp-explain">候选会出现在这里。客户端用 <code>mc-pixel.exe mcp --desktop</code> 指向当前资源目录。</p> :
      <div className="mcp-grid">
        <div className="mcp-list" aria-label="MCP 候选列表">{candidates.map(proposal =>
          <button key={proposal.proposalId} className="mcp-item" title={proposal.assetId}
            disabled={busy} aria-pressed={current?.proposalId === proposal.proposalId}
            onClick={() => onSelect(proposal.proposalId)}>
            <span><strong>{proposal.assetId.split("/").at(-1)}</strong><small>{names[proposal.state]}</small></span>
            <span className="mono">{proposal.diff.changedPixels} px</span>
          </button>)}</div>
        {current ? <div className="mcp-detail">
          <strong title={current.assetId}>{current.assetId}</strong>
          <div className="mcp-summary mono">r{current.baseRevision} · {current.diff.changedPixels} 像素 · {current.diff.visibleChangedPixels} 可见
            {current.diff.visibleChangedPixels === 0 && "（仅透明通道下颜色）"}</div>
          <span className="mcp-box mono">区域 ({current.diff.bounds.x}, {current.diff.bounds.y}) · {current.diff.bounds.width}×{current.diff.bounds.height}</span>
          <div className="mcp-pixels">{current.diff.pixels.map(pixel =>
            <span className="mono" key={pixel.x + ":" + pixel.y}>({pixel.x},{pixel.y}) <Color value={pixel.before}/> → <Color value={pixel.after}/></span>)}</div>
          {current.diff.pixelsTruncated && <small className="mcp-box">仅列出前 {current.diff.pixels.length} 个坐标。源帧和每帧边框按候选的全部改动计算。</small>}
          {current.state === "draft" && <p className="mcp-box">变更已进入画布。可撤销，确认后用顶部「保存」。</p>}
          {proposalAdopt && current.state !== "draft" && <p className="mcp-box">采纳回执：{receiptDetail(proposalAdopt)}</p>}
          {proposalReject && <p className="mcp-box">拒绝回执：{receiptDetail(proposalReject)}</p>}
          {proposalSave && <p className="mcp-box">保存回执：{receiptDetail(proposalSave)}</p>}
          {current.state === "saved" && !proposalSave && <p className="mcp-box">候选已保存；近期保存详情不再可用。</p>}
          {current.state === "stale" && <p className="mcp-box">源文档已变更，不可再采纳。请让 MCP 按当前版本重新提交。</p>}
          {pending && <div className="mcp-buttons">
            {!isCurrentAsset && <button className="btn compact" disabled={busy} onClick={() => onFocus(current.assetId)}>打开对应材质</button>}
            {matches && previewFrame !== null && <button className="btn compact" disabled={busy}
              onClick={() => onPreview(null)}>返回画布</button>}
            {matches && previewFrame === null && frames.some(tile => tile.frame === -1) && <button className="btn compact"
              disabled={busy} onClick={() => onPreview(-1)}>在画布预览</button>}
            <button className="btn compact" disabled={busy} onClick={onReject}>拒绝</button>
            <button className="btn primary compact" disabled={!matches || busy} onClick={onApply}>采纳到草稿</button>
          </div>}
          {matches && frames.some(tile => tile.frame >= 0) && <div className="mcp-frame-choices" role="group" aria-label="候选源帧">
            <span className="mcp-box">候选源帧 · {frames.length} 帧</span>
            {frames.length <= 8 ? frames.map(tile => <button className="btn compact" key={tile.frame}
              aria-label={"预览源帧 F" + tile.frame} aria-pressed={previewFrame === tile.frame} disabled={busy} onClick={() => onPreview(tile.frame)}>
              预览源帧 F{tile.frame}<small aria-hidden="true"> · {tile.changed} px</small></button>)
              : <select aria-label="预览候选源帧" value={previewFrame ?? ""} disabled={busy}
                onChange={event => onPreview(event.target.value ? Number(event.target.value) : null)}>
                <option value="">选择源帧</option>
                {frames.map(tile => <option value={tile.frame} key={tile.frame}>F{tile.frame} · {tile.changed} px</option>)}
              </select>}
          </div>}
        </div> : <p className="mcp-explain">选择候选查看改动。预览和提案都不会写文件。</p>}
      </div>}
  </section>;
}
