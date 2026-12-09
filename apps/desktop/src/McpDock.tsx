import type { McpState, Proposal, ProposalDetail, RGBA, Snapshot } from "./api.ts";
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

export function McpDock({ state, detail, doc, workspace, busy, previewing, onClose, onToggle, onSelect, onFocus, onPreview, onApply, onReject }: {
  state: McpState;
  detail: ProposalDetail | null;
  doc: Snapshot | null;
  workspace: boolean;
  busy: boolean;
  previewing: boolean;
  onClose: () => void;
  onToggle: () => void;
  onSelect: (proposalId: string) => void;
  onFocus: (assetId: string) => void;
  onPreview: () => void;
  onApply: () => void;
  onReject: () => void;
}) {
  const current = detail && state.proposals.find(p => p.proposalId === detail.proposal.proposalId);
  const isCurrentAsset = current && doc?.assetId === current.assetId;
  const matches = isCurrentAsset && doc?.revision === current.baseRevision;
  const pending = current?.state === "proposal";
  const candidates = [...state.proposals].reverse();
  return <section className="mcp-dock" aria-label="MCP 桌面联动">
    <header className="mcp-head">
      <span className="kicker">MCP / REVIEW</span>
      <h2>候选变更</h2>
      <span className="mcp-state">{state.error ? "连接不可用" : state.seenCli ? "已收到客户端连接探测" :
        state.listening ? "等待客户端连接" : state.enabled ? "联动初始化中" : "尚未启用"}</span>
      <button className="btn compact" onClick={onToggle} disabled={!workspace || busy}>
        {state.enabled ? "关闭联动" : "开启本机联动"}
      </button>
      <button className="icon-btn" onClick={onClose} title="收起候选栏" aria-label="收起 MCP 候选栏"><Icon name="close"/></button>
    </header>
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
          {current.diff.pixelsTruncated && <small className="mcp-box">仅列出前 {current.diff.pixels.length} 个坐标；区域标记覆盖全部改动。</small>}
          {current.state === "draft" && <p className="mcp-box">变更已进入画布。可撤销，确认后用顶部「保存」。</p>}
          {current.state === "stale" && <p className="mcp-box">源文档已变更，不可再采纳。请让 MCP 按当前版本重新提交。</p>}
          {pending && <div className="mcp-buttons">
            {!isCurrentAsset && <button className="btn compact" disabled={busy} onClick={() => onFocus(current.assetId)}>打开对应材质</button>}
            {matches && <button className="btn compact" aria-pressed={previewing} disabled={busy} onClick={onPreview}>{previewing ? "返回画布" : "在画布预览"}</button>}
            <button className="btn compact" disabled={busy} onClick={onReject}>拒绝</button>
            <button className="btn primary compact" disabled={!matches || busy} onClick={onApply}>采纳到草稿</button>
          </div>}
        </div> : <p className="mcp-explain">选择候选查看改动。预览和提案都不会写文件。</p>}
      </div>}
  </section>;
}
