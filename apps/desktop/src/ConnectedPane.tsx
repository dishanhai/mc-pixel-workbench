import { useEffect, useMemo, useRef, useState } from "react";
import { api, normalizeFailure } from "./api.ts";
import type { Failure } from "./api.ts";
import { hitSeam, readSeam, seams, sourcePixel } from "./connected.ts";
import type { Connected, Pattern } from "./connected.ts";

function Preview({ view, onOpen, busy }: { view: Connected; onOpen: (id:string)=>void; busy: boolean }) {
  const canvas=useRef<HTMLCanvasElement>(null);
  const edges=useMemo(()=>seams(view),[view]);
  const [pick,setPick]=useState<{index:number;offset:number}|null>(null);
  const n=view.tileSize;
  useEffect(()=>{
    const c=canvas.current, ctx=c?.getContext("2d"); if (!c || !ctx) return;
    const image=ctx.createImageData(n*3,n*3);
    for(let y=0;y<n*3;y++) for(let x=0;x<n*3;x++) {
      const p=sourcePixel(view,Math.floor(y/n)*3+Math.floor(x/n),x%n,y%n);
      if(!p) continue;
      const i=(p.y*p.sheet.width+p.x)*4,o=(y*n*3+x)*4;
      for(let k=0;k<4;k++) image.data[o+k]=p.sheet.rgba[i+k];
    }
    ctx.putImageData(image,0,0);
  },[view,n]);
  const edge=pick && edges[pick.index];
  const pair=edge && readSeam(view,edge,pick.offset);
  function step(delta:number) {
    setPick(old=>({index:old?(old.index+delta+edges.length)%edges.length:delta<0?edges.length-1:0,
      offset:old?.offset??Math.floor(n/2)}));
  }
  return <>
    <div className="ctm-view">
      <canvas ref={canvas} width={3*n} height={3*n} aria-label="3×3 连接材质预览"
        onClick={e=>{const r=e.currentTarget.getBoundingClientRect();
          setPick(hitSeam(view,edges,(e.clientX-r.left)*3*n/r.width,(e.clientY-r.top)*3*n/r.height));}}/>
      {edge && <svg className="ctm-marker" aria-hidden="true" viewBox="0 0 3 3">
        <line x1={edge.cell%3+(edge.axis==="right"?1:0)} y1={Math.floor(edge.cell/3)+(edge.axis==="down"?1:0)}
          x2={edge.cell%3+1} y2={Math.floor(edge.cell/3)+1} vectorEffect="non-scaling-stroke"/>
      </svg>}
    </div>
    <p>点两格之间的接缝，核对两侧像素。</p>
    <div className="ctm-actions"><button className="btn compact" disabled={!edges.length} onClick={()=>step(-1)}>上一条接缝</button>
      <button className="btn compact" disabled={!edges.length} onClick={()=>step(1)}>下一条接缝</button></div>
    {pair && pick && <div aria-label="接缝来源" className="ctm-sources">
      <label>沿接缝像素 <input type="number" min={0} max={n-1} value={pick.offset}
        onChange={e=>{const v=e.currentTarget.valueAsNumber;if(Number.isInteger(v)&&v>=0&&v<n)setPick({...pick,offset:v});}}/></label>
      {pair.map((p,i)=>p && <div key={i}><small>{edge.axis==="right"?(i?"右侧":"左侧"):(i?"下侧":"上侧")} · ({p.x}, {p.y})</small>
        <code>{p.assetId}</code><span>RGBA {p.rgba.join(", ")}</span>
        <button className="btn compact" disabled={busy} aria-label={i?"打开第二侧源图":"打开第一侧源图"} onClick={()=>onOpen(p.assetId)}>打开源图</button></div>)}
      <small>{pair[0]?.rgba.join()===pair[1]?.rgba.join()?"两侧取样值相同。":"两侧取样值不同，仅供复核，不判定为错误。"}</small>
    </div>}
  </>;
}
export function ConnectedPane({ sessionId, assetId, revision, visible, busy, onOpen }: {
  sessionId: number; assetId:string; revision:number; visible:boolean; busy:boolean; onOpen:(id:string)=>void;
}) {
  const [open,setOpen]=useState(false), [pattern,setPattern]=useState<Pattern>("wall"), [refresh,reload]=useState(0);
  const [result,setResult]=useState<{key:string; view?:Connected; error?:Failure}|null>(null);
  const key=JSON.stringify([sessionId,assetId,revision,pattern,refresh]);
  useEffect(()=>{
    if(!open||!visible) {setResult(null); return;}
    let active=true;
    api.connectedPreview(sessionId,assetId,revision,pattern).then(view=>{if(active)setResult({key,view});})
      .catch(error=>{if(active)setResult({key,error:normalizeFailure(error)});});
    return ()=>{active=false;};
  },[open,visible,key,sessionId,assetId,revision,pattern]);
  const current=result?.key===key?result:null;
  return <details className="inspect-pane ctm-pane" onToggle={e=>setOpen(e.currentTarget.open)}>
    <summary>连接材质预览</summary>
    {open && visible && <>
      <p>LDLib · 单面离线预览，不代表游戏渲染。</p>
      <div className="ctm-actions">{([["wall","整墙"],["outer","外角"],["inner","内角"]] as const).map(([id,label])=>
        <button key={id} className="btn compact" aria-pressed={pattern===id} onClick={()=>setPattern(id)}>{label}</button>)}
        <button className="btn compact" onClick={()=>reload(n=>n+1)}>刷新</button></div>
      {current?.view ? <Preview key={key} view={current.view} busy={busy} onOpen={onOpen}/> :
        <p role="status">{current?.error ? current.error.code+" · "+current.error.message : "正在读取当前材质…"}</p>}
    </>}
  </details>;
}
