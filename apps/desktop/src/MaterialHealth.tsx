import { useEffect, useRef, useState } from "react";
import { api, normalizeFailure } from "./api.ts";
import type { Failure } from "./api.ts";
import type { HealthAsset, HealthDraft, HealthItem, HealthProgress, HealthRequest, HealthScope } from "./material-health.ts";
import { findingMessage, NEW_HEALTH_ASSET, pendingCount, scopeNames } from "./material-health.ts";

type Props = {
  open: boolean;
  sessionId: number;
  scope: HealthScope;
  requests: Record<HealthScope, HealthRequest | null>;
  draft?: HealthDraft;
  draftKey?: string;
  selectedLabel: string;
  exportLabel: string;
  onScope: (scope: HealthScope) => void;
  onClose: () => void;
  onLocate: (location: HealthAsset) => void;
  canLocate: (location: HealthAsset) => boolean;
};
type Active = { id: number; scope: HealthScope; report: HealthProgress; items: HealthItem[]; label: string; target?: string; draftKey?: string };
const scopes = Object.keys(scopeNames) as HealthScope[];

export function MaterialHealth({ open, sessionId, scope, requests, draft, draftKey, selectedLabel, exportLabel, onScope, onClose, onLocate, canLocate }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [run, setRun] = useState<Active | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [busy, setBusy] = useState(false);
  const controlling = useRef(false);
  const step = useRef<Promise<void> | null>(null);
  const running = run?.report.status === "running";
  const visibleRun = run?.scope === scope ? run : null;
  const stepFailure = useRef(false);

  useEffect(() => {
    if (open && !dialog.current?.open) dialog.current?.showModal();
    if (!open && dialog.current?.open) dialog.current.close();
  }, [open]);

  useEffect(() => {
    if (!open || !run || !running || busy || failure) return;
    const id = run.id;
    const timer = window.setTimeout(() => {
      if (controlling.current || step.current) return;
      step.current = api.healthStep(sessionId, id).then(report => {
        setRun(previous => previous?.id === id ? {
          ...previous, report, items: report.item ? [...previous.items, report.item] : previous.items,
        } : previous);
      }).catch(error => {
        stepFailure.current = true;
        setFailure(normalizeFailure(error));
      }).finally(() => { step.current = null; });
    }, 25);
    return () => window.clearTimeout(timer);
  }, [open, run, sessionId, running, busy, failure]);

  async function control(action: "pause" | "resume" | "cancel") {
    if (!run || controlling.current) return;
    controlling.current = true;
    setBusy(true);
    setFailure(null);
    try {
      await step.current;
      const request = requests[run.scope];
      const revision = action === "resume" && request && request.scope !== "changed" && request.assetId === run.target
        ? request.expectedRevision : undefined;
      const report = await api.healthControl(sessionId, run.id, action,
        action === "resume" && run.scope === "changed" ? draft : undefined, revision);
      stepFailure.current = false;
      setRun(previous => previous?.id === run.id ? {
        ...previous, report, items: action === "resume" ? [] : previous.items,
        draftKey: action === "resume" ? draftKey : previous.draftKey,
      } : previous);
    } catch (error) {
      setFailure(normalizeFailure(error));
    } finally {
      controlling.current = false;
      setBusy(false);
    }
  }

  async function start() {
    const request = requests[scope];
    if (!request || controlling.current || running && !failure) return;
    controlling.current = true;
    setBusy(true);
    setFailure(null);
    try {
      await step.current;
      if (run && (running || run.report.status === "paused") && !stepFailure.current) {
        await api.healthControl(sessionId, run.id, "cancel");
      }
      const snapshot = await api.healthStart(sessionId, request);
      setRun({ id: snapshot.runId, scope: snapshot.scope, label: scope === "selected" ? selectedLabel : scope === "pre-export" ? exportLabel : "启动时的编辑器草稿",
        draftKey, target: request.scope === "changed" ? undefined : request.assetId, items: [], report: { status: snapshot.total ? "running" : "done",
          total: snapshot.total, truncated: snapshot.truncated, checked: 0, unreadable: 0, item: null } });
    } catch (error) {
      setFailure(normalizeFailure(error));
    } finally {
      stepFailure.current = false;
      controlling.current = false;
      setBusy(false);
    }
  }

  function dismiss(located?: () => void) {
    if (controlling.current) return;
    if (running) void control("pause");
    onClose();
    located?.();
  }

  const report = visibleRun?.report;
  return <dialog ref={dialog} className="health-dialog" aria-labelledby="health-title"
    onCancel={event => { event.preventDefault(); dismiss(); }}>
    {open && <>
      <h2 id="health-title">材质体检</h2>
      <p>只读检查，不修改原件、草稿或导出路径。结果不是游戏内验收。</p>
      <div className="health-scopes" role="group" aria-label="体检范围">
        {scopes.map(name => <button className="btn compact" key={name} aria-pressed={name === scope}
          disabled={busy || running && !failure || !requests[name]} onClick={() => onScope(name)}>{scopeNames[name]}</button>)}
      </div>
      <p className="health-description">{scope === "selected" ? "本次只检查 " + selectedLabel
        : scope === "changed" ? "检查本会话内尚未保存的像素、动画时序和新 PNG 草稿，不扫描未编辑的文件。"
          : "按当前导出项生成相同的内存候选：" + exportLabel + "。不选择路径、不写入文件。"}</p>
      <p className="quiet health-limits">每轮最多 64 项：检查 PNG、动画时序、方块或物品图块尺寸，以及可识别的 2×2 混素；每项最多比较 8 份样本，不扫描整包。</p>
      <div className="health-actions">
        <button className="btn primary compact" onClick={() => void start()} disabled={busy || running && !failure || !requests[scope]}>开始体检</button>
        {running && !failure && <button className="btn compact" onClick={() => void control("pause")} disabled={busy}>暂停体检</button>}
        {report?.status === "paused" && <button className="btn compact" onClick={() => void control("resume")} disabled={busy}>继续体检</button>}
        {(running || report?.status === "paused") && <button className="btn compact" onClick={() => void control("cancel")} disabled={busy}>取消体检</button>}
      </div>
      {failure && <p className="health-error" role="alert">{failure.message} <small>{failure.code}</small></p>}
      {report && <>
        <div className="health-progress" role="status" aria-live="polite">
          <strong>{failure ? "已中断" : busy ? "正在处理" : ({
            running: "检查中", paused: "已暂停", cancelled: "已取消", done: "检查结束",
          })[report.status]}</strong>
          <span>已检查 {report.checked} · 无法读取 {report.unreadable} · 待检查 {pendingCount(report)} · 已截断 {report.truncated}</span>
        </div>
        <p className="quiet">{visibleRun?.label}{report.status === "paused" && " · 继续时重新读取当前草稿并从头复核。"}</p>
        <div className="health-results" aria-label="体检结果">
          {!report.total && <p className="quiet">当前范围没有符合条件的材质。</p>}
          {visibleRun?.items.map(item => <section key={item.assetId} className="health-item">
            <strong title={item.assetId}>{item.assetId === NEW_HEALTH_ASSET ? "未保存新图" : item.assetId}</strong>
            {item.candidate && <p>导出候选：PNG {item.candidate.pngBytes} B{item.candidate.metadataBytes ? " · .mcmeta " + item.candidate.metadataBytes + " B" : ""} · 未写入</p>}
            {item.comparisons && item.comparisons.scope !== "not-run" && <p className="quiet">
              {item.comparisons.scope === "siblings" ? "同目录样本" : "已改草稿样本"}：已比较 {item.comparisons.checked} · 无法读取 {item.comparisons.unreadable} · 已截断 {item.comparisons.truncated}
            </p>}
            {item.error && <p className="health-error">{item.error.message} <small>{item.error.code}</small></p>}
            {!item.error && !item.findings.length && <p className="quiet">{item.state === "checked"
              ? "本范围内未发现问题。" : "无法读取，未验证。"}</p>}
            {item.findings.map((finding, index) => {
              const destinations = finding.assets.filter(asset => canLocate(asset) &&
                (asset.assetId !== NEW_HEALTH_ASSET || visibleRun.draftKey === draftKey));
              const first = destinations[0];
              return <div className="health-finding" key={index}>
                <span><small>{finding.severity === "error" ? "错误" : finding.certainty !== "confirmed" ? "线索" : "检查项"}</small> {findingMessage(finding)}
                  {first?.sourceFrame != null && " · F" + first.sourceFrame}
                  {first?.roi && " · (" + first.roi.x + ", " + first.roi.y + ")"}</span>
                {destinations.length > 0 && <div className="health-places">
                  {destinations.map((location, place) => <button className="btn compact" key={place} disabled={busy || running && !failure}
                    title={location.assetId === NEW_HEALTH_ASSET ? "未保存新图" : location.assetId}
                    onClick={() => dismiss(() => onLocate(location))}>{destinations.length === 1 ? "定位" : "定位 " + (place+1)}</button>)}
                </div>}
              </div>;
            })}
          </section>)}
        </div>
      </>}
      <div className="dialog-actions"><button className="btn" onClick={() => dismiss()} disabled={busy}>关闭体检</button></div>
    </>}
  </dialog>;
}
