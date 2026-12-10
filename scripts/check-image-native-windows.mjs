// Windows native smoke of the embedded debug EXE. Uses a temporary workspace and isolated WebView2 profile.

import { spawn, execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, writeFile, readFile, unlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createServer } from "node:net";
import { createInterface } from "node:readline";
import assert from "node:assert/strict";
const dir=await mkdtemp(join(tmpdir(),"pixel-v31-native-"));
const file=join(dir,"precise.png");
const reserve=createServer();reserve.listen(0,"127.0.0.1");await once(reserve,"listening");const port=reserve.address().port;await new Promise(r=>reserve.close(r));
const app=spawn(resolve("apps/desktop/src-tauri/target/debug/mc-pixel-workbench-desktop.exe"),[],{windowsHide:true,stdio:"ignore",env:{...process.env,WEBVIEW2_USER_DATA_FOLDER:join(dir,"profile"),WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port="+port}});
let ws;
let cli;
async function wait(check,t=8000){const end=Date.now()+t;while(Date.now()<end){try{const v=await check();if(v)return v;}catch{} await new Promise(r=>setTimeout(r,55));} throw Error("timeout "+check);}
try{
 const tab=await wait(async()=> (await (await fetch("http://127.0.0.1:"+port+"/json/list")).json()).find(t=>t.type==="page"),15000);
 ws=new WebSocket(tab.webSocketDebuggerUrl);await once(ws,"open");
 const pending=new Map();let seq=0;
 ws.onmessage=({data})=>{const d=JSON.parse(data),p=pending.get(d.id);if(p){pending.delete(d.id);d.error?p[1](d.error):p[0](d.result);}};
 const send=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;pending.set(id,[resolve,reject]);ws.send(JSON.stringify({id,method,params}));});
 async function read(expression){const r=await send("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value;}
 const click=label=>read('(()=>{const b=[...document.querySelectorAll("button")].find(b=>b.textContent.trim()==='+JSON.stringify(label)+'||b.getAttribute("aria-label")==='+JSON.stringify(label)+'); if(!b||b.disabled)return false;b.click();return true;})()');
 async function ownPicker(file, inputId=1001, title=null){
 const ps = [
 '$ErrorActionPreference="Stop"; Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;',
 '$pidOwn='+app.pid+';$fixture='+JSON.stringify(file).replaceAll("\\\\","\\")+';$title='+JSON.stringify(title??"")+';',
 'Add-Type -TypeDefinition @\'',
 'using System; using System.Text; using System.Runtime.InteropServices;',
 'public static class OwnPicker {',
 ' public delegate bool EnumChild(IntPtr handle, IntPtr data);',
 ' [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumChild fn,IntPtr data);',
 ' [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);',
 ' [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hwnd,StringBuilder name,int max);',
 ' [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hwnd,uint msg,IntPtr w,string text);',
 ' [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr w,IntPtr l);',
 ' public static bool Open(IntPtr h, string path, int inputId) {',
 ' IntPtr name=IntPtr.Zero, open=IntPtr.Zero;',
 ' EnumChildWindows(h,(w,d)=>{ var cls=new StringBuilder(128);GetClassName(w,cls,128);int id=GetDlgCtrlID(w); ',
 ' if(cls.ToString()=="Edit" && id==inputId)name=w; if(cls.ToString()=="Button" && id==1)open=w;return true;',
 ' },IntPtr.Zero);',
 ' if(name==IntPtr.Zero || open==IntPtr.Zero)return false;',
 ' SendMessage(name,12,IntPtr.Zero,path);return PostMessage(open,245,IntPtr.Zero,IntPtr.Zero);',
 ' }}',
 "'@",
 '$R=[System.Windows.Automation.AutomationElement];$S=[System.Windows.Automation.TreeScope];$P=[System.Windows.Automation.PropertyCondition];',
 '$until=(Get-Date).AddSeconds(12); do {',
 ' foreach($w in $R::RootElement.FindAll($S::Children,$P::new($R::ProcessIdProperty,$pidOwn))){',
 '  if($w.Current.ClassName -eq "#32770" -and (!$title -or $w.Current.Name -eq $title) -and [OwnPicker]::Open([IntPtr]$w.Current.NativeWindowHandle,$fixture,' + inputId + ')){exit 0}',
 ' } Start-Sleep -Milliseconds 150;',
 '} while((Get-Date) -lt $until); exit 6;'
 ].join("\n");
 await new Promise((ok,bad)=>execFile("powershell.exe",["-NoProfile","-EncodedCommand",Buffer.from(ps,"utf16le").toString("base64")],{windowsHide:true,timeout:18500},(e,stdout,stderr)=>e?bad(Error("Native picker exit "+e.code+" "+stdout.slice(0,2500)+" "+stderr)):ok(stdout)));
 }
 await wait(()=>read('Boolean(document.querySelector("h1"))'));
 if (!process.argv.some(arg=>arg==="--versions"||arg==="--rescue")) {
 assert.ok(await click("新建 PNG"));
 assert.ok(await click("创建草稿"));
 assert.equal(await read('document.querySelector(".view-label").textContent.includes("16 × 16")'),true);
 async function numeric(label,value){
  await read('(()=>{const t=document.querySelector('+JSON.stringify('[aria-label="'+label+'"]')+');t.focus();t.select();})()');
  await send("Input.insertText",{text:String(value)});
 }
 await numeric("新图笔色 Alpha",128);
 await read('(()=>{const c=document.querySelector(".pixel-canvas"); c.focus(); c.dispatchEvent(new KeyboardEvent("keydown",{key:"ArrowRight",bubbles:true}));c.dispatchEvent(new KeyboardEvent("keydown",{key:" ",code:"Space",bubbles:true}));})()');
 await wait(()=>read('!document.querySelector("[aria-label=撤销]").disabled'));
 assert.ok(await read('[...document.querySelectorAll(".tool-btn")].find(b=>b.title.startsWith("选区")).click()||true'));
 await numeric("源选区 X",1);
 await numeric("目标 X",2);
 await wait(()=>read('document.querySelector(".precision-bar").textContent.includes("尚未应用")'));
 await new Promise(r=>setTimeout(r,160)); // Let button transitions settle before capture.
 await writeFile(join(dir,"precision-preview.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
 assert.ok(await click("应用变换"));
 await wait(()=>read('!document.querySelector(".precision-row select")'));
 assert.ok(await click("撤销"));
 await wait(()=>read('!document.querySelector("[aria-label=重做]").disabled'));
 assert.ok(await click("重做"));
 assert.ok(await click("保存"));
 await ownPicker(file).catch(async error=>{ console.log(await read('document.querySelector("footer").textContent+" "+document.querySelector(".notice")?.textContent')); throw error; });
 await wait(()=>read('document.querySelector("footer").textContent.includes("已保存")')).catch(async e=>{console.log(await read('document.querySelector(".notice")?.textContent')); throw e});
 const bytes=await readFile(file);
 assert.equal(bytes.readUInt32BE(16),16); assert.equal(bytes.readUInt32BE(20),16);
 const reread=await read('__TAURI_INTERNALS__.invoke("open_texture",{assetId:"precise.png"})');
 assert.deepEqual(reread.rgba.slice(0,16),[0,0,0,0,0,0,0,0,242,201,130,128,0,0,0,0]);
 assert.equal(reread.animation,null);
 await assert.rejects(readFile(file+".mcmeta"),{code:"ENOENT"});
 if (process.argv.includes("--transfer") || process.argv.includes("--health")) {
  const external=await mkdtemp(join(tmpdir(),"pixel-v32-external-"));
  const original=join(external,"animated.png"), imported=join(dir,"imported.png");
  const output=join(external,"exported.png"), frame=join(external,"frame.png");
  const png=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAAGCAYAAADpJ08yAAAAQUlEQVR4AQE2AMn/ABAgMIAQIDCAABAgMIAAAAAAAABQ//8AUP//AABQ//8AUP//AAD/QP8A/0D/AAD/QP8A/0D/t9EU0Wd4R5cAAAAASUVORK5CYII=","base64");
  const metadata=JSON.stringify({fixture_note:{keep:true},animation:{frametime:2,frames:[0,1,{index:0,time:5,tag:"keep"}]}});
  await writeFile(original,png); await writeFile(original+".mcmeta",metadata);

  assert.ok(await click("导入 / 导出"));
  await wait(()=>read('document.querySelector("#transfer-title")?.parentElement.open'));
  assert.ok(await click("导入 PNG"));
  await ownPicker(original,1148);
  await ownPicker(imported,1001);
  await wait(()=>read('document.querySelector("footer").textContent.includes("已导入 imported.png")'));
  assert.deepEqual(await readFile(imported),png);
  assert.equal(await readFile(imported+".mcmeta","utf8"),metadata);
  assert.ok(await click("播放步 3，源帧 F0，5 tick"));
  await read('(()=>{const t=document.querySelector("[aria-label=当前播放步时长]");t.focus();t.select();})()');
  await send("Input.insertText",{text:"11"});
  assert.ok(await click("设定 tick"));
  await wait(()=>read('Boolean(document.querySelector(".timeline-draft"))'));

  let healthCandidateBytes;
  if (process.argv.includes("--health")) {
   await writeFile(join(dir,"damaged.png"),Buffer.from("not a PNG"));
   assert.ok(await click("导入 / 导出"));
   await wait(()=>read('document.querySelector("#transfer-title")?.parentElement.open'));
   assert.ok(await click("导出前体检"));
   await wait(()=>click("开始体检"));
   const report=await wait(()=>read('(()=>{const d=document.querySelector(".health-dialog[open]");if(!d)return null;return d.querySelector(".health-progress")?.textContent.includes("检查结束")?d.innerText:null;})()'));
   assert.match(report,/已检查\s+1/);
   assert.match(report,/导出前/);
   assert.match(report,/同目录样本[^\n]*无法读取\s+[1-9]\d*/);
   const receipt=report.match(/导出候选：PNG\s+(\d+)\s+B\s*·\s*\.mcmeta\s+(\d+)\s+B/);
   assert.ok(receipt,report);
   healthCandidateBytes=receipt.slice(1).map(Number);
   assert.deepEqual(await readFile(imported),png);
   assert.equal(await readFile(imported+".mcmeta","utf8"),metadata);
   await assert.rejects(readFile(output),{code:"ENOENT"});
   await writeFile(join(dir,"health-pre-export.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
   await wait(()=>click("关闭体检"));
   if(await read('document.querySelector("#transfer-title")?.parentElement.open')) await click("关闭");
   console.log(JSON.stringify({status:"PASS",phase:"3.5 pre-export health",report}));
  }

  assert.ok(await click("导入 / 导出"));
  await wait(()=>read('document.querySelector("#transfer-title")?.parentElement.open'));
  await send("Emulation.setDeviceMetricsOverride",{width:704,height:544,deviceScaleFactor:1,mobile:false});
  await wait(()=>read('innerWidth===704'));
  assert.ok(await read('document.querySelector(".project-bar").scrollWidth<=704 && document.querySelector("dialog[open]").getBoundingClientRect().right<=704'));
  await writeFile(join(dir,"transfer-narrow.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
  await send("Emulation.clearDeviceMetricsOverride");
  await writeFile(join(dir,"transfer-menu.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
  assert.ok(await click("导出材质"));
  await ownPicker(output,1001);
  await wait(()=>read('document.querySelector("footer").textContent.includes("已导出 exported.png")'));
  assert.deepEqual(await readFile(output),png);
  const exported=JSON.parse(await readFile(output+".mcmeta","utf8"));
  assert.deepEqual(exported.animation.frames,[0,1,{index:0,time:11,tag:"keep"}]);
  assert.deepEqual(exported.fixture_note,{keep:true});
  if (healthCandidateBytes) assert.deepEqual([(await readFile(output)).length,(await readFile(output+".mcmeta")).length],healthCandidateBytes);
  assert.equal(await readFile(imported+".mcmeta","utf8"),metadata);
  assert.equal(await readFile(original+".mcmeta","utf8"),metadata);
  assert.ok(await read('Boolean(document.querySelector(".timeline-draft"))'));

  assert.ok(await click("导入 / 导出"));
  await wait(()=>read('document.querySelector("#transfer-title")?.parentElement.open'));
  assert.ok(await click("导出源帧"));
  await ownPicker(frame,1001);
  await wait(()=>read('document.querySelector("footer").textContent.includes("已导出 frame.png")'));
  const frameBytes=await readFile(frame);
  assert.equal(frameBytes.readUInt32BE(16),2); assert.equal(frameBytes.readUInt32BE(20),2);
  await assert.rejects(readFile(frame+".mcmeta"),{code:"ENOENT"});
  console.log(JSON.stringify({status:"PASS",phase:"3.2 native transfer",dir,external,checks:[
    "two native import pickers","paired byte-exact import","export unsaved timing","preserve unknown fields","source files and draft untouched","single source frame no sidecar"]}));
 }
 if (process.argv.some(arg=>arg==="--mcp"||arg==="--mcp-frames"||arg==="--live-receipts")) {
  assert.ok(await click("MCP"));
  await wait(()=>click("开启本机联动")).catch(async error=>{
   console.log(await read('document.querySelector(".mcp-dock")?.innerText??document.querySelector("main")?.innerText'));
   throw error;
  });
  await wait(()=>read('/等待|本机入口已开启/.test(document.querySelector(".mcp-state")?.textContent??"")'));
  cli=spawn(resolve("target/debug/mc-pixel.exe"),["mcp","--desktop",dir],{windowsHide:true,stdio:["pipe","pipe","inherit"]});
  const lines=createInterface({input:cli.stdout})[Symbol.asyncIterator]();
  let rpcId=0;
  async function rpc(method,params) {
   const id=++rpcId;
   cli.stdin.write(JSON.stringify({jsonrpc:"2.0",id,method,params})+"\n");
   let timer;
   const response=await Promise.race([lines.next(),new Promise((_,reject)=>{
    timer=setTimeout(()=>reject(Error("MCP timed out: "+method)),10000);
   })]).finally(()=>clearTimeout(timer));
   assert.equal(response.done,false,"MCP closed without reply");
   const msg=JSON.parse(response.value);
   assert.equal(msg.id,id);
   assert.ok(!msg.error,JSON.stringify(msg.error));
   return msg.result;
  }
  await rpc("initialize",{protocolVersion:"2025-06-18",capabilities:{},clientInfo:{name:"native-receipts",version:"1"}});
  cli.stdin.write(JSON.stringify({jsonrpc:"2.0",method:"notifications/initialized"})+"\n");
  assert.deepEqual((await rpc("tools/list",{})).tools.map(tool=>tool.name).sort(),["audit_assets","commit_edit","inspect_asset","list_assets","propose_edit"]);
  async function tool(name,args) {
   let r;
   for(let attempt=0;attempt<8;attempt++) {
    r=await rpc("tools/call",{name,arguments:args});
    if(!r.isError||r.structuredContent?.code!=="DESKTOP_BUSY") break;
    // A known pre-dispatch rejection, not a timeout or an uncertain write.
    await new Promise(r=>setTimeout(r,25));
   }
   assert.ok(!r.isError,JSON.stringify(r));
   return r.structuredContent ?? JSON.parse(r.content.find(c=>c.type==="text").text);
  }
  const assetId="precise.png";
  const listing=await tool("list_assets",{});
  assert.equal(listing.capabilities.commitMode,"status_only");
  assert.equal(listing.diskSaveEnabled,false);
  const current=await tool("inspect_asset",{assetId});
  const edit=await tool("propose_edit",{assetId,baseRevision:current.revision,edits:[{x:3,y:1,rgba:[4,27,88,128]}]});
  const receipt=()=>tool("commit_edit",{proposalId:edit.proposalId});
  const proposed=await receipt();
  assert.equal(proposed.state,"proposal");
  assert.deepEqual(proposed.diff.sourceFrames,[0]);
  assert.deepEqual(await readFile(file),bytes);
  await wait(()=>read('Boolean(document.querySelector(".mcp-item:not(:disabled)"))'));
  await read('document.querySelector(".mcp-item").click()');
  await wait(()=>read('Boolean(document.querySelector(".mcp-detail"))'));
  await click("打开对应材质");
  await wait(()=>read('[...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="采纳到草稿"&&!b.disabled)'));
  assert.ok(await click("采纳到草稿"));
  await wait(()=>read('document.querySelector(".mcp-item").textContent.includes("已采纳")'));
  const draftReceipt=await receipt();
  assert.equal(draftReceipt.state,"draft");
  assert.deepEqual(await readFile(file),bytes);
  assert.ok(await click("保存"));
  await wait(()=>read('document.querySelector("footer").textContent.includes("已保存到磁盘")'));
  const saved=await receipt();
  assert.ok(listing.sessionId);
  assert.equal(proposed.sessionId,listing.sessionId);
  assert.equal(draftReceipt.sessionId,listing.sessionId);
  assert.equal(saved.sessionId,listing.sessionId);
  assert.equal(proposed.appliedRevision,null);
  assert.equal(draftReceipt.sourceSaveRevision,null);
  assert.equal(draftReceipt.saved,false);
  assert.equal(saved.sourceSaveRevision,draftReceipt.appliedRevision);
  assert.equal(saved.saved,true);
  assert.notDeepEqual(await readFile(file),bytes);
  assert.equal((await tool("inspect_asset",{assetId})).assetId,assetId);
  console.log(JSON.stringify({status:"PASS",phase:"3.3 native MCP",proposed,draftReceipt,saved}));
  if (process.argv.includes("--live-receipts")) {
   const seqExpr='Number(document.querySelector("[data-receipt-sequence]")?.getAttribute("data-receipt-sequence")||0)';
   await wait(()=>read(seqExpr));
   await wait(()=>read('document.querySelector("details.mcp-activity > summary")?.textContent.includes("读取材质")'));
   await read('document.querySelector("details.mcp-activity > summary").click()');
   await wait(()=>click("暂停跟随"));
   const pausedSequence=await read(seqExpr);
   await read('document.querySelector("input[aria-label=筛选材质]").focus()');
   for(let i=0;i<40;i++) await tool("inspect_asset",{assetId});
   await wait(async()=>await read('Number(document.querySelector("[data-receipt-head]")?.getAttribute("data-receipt-head")||0)')>=pausedSequence+40);
   assert.equal(await read(seqExpr),pausedSequence);
   assert.equal(await read('document.activeElement.getAttribute("aria-label")'),"筛选材质");
   await wait(()=>click("继续跟随"));
   await wait(async()=>await read(seqExpr)>=pausedSequence+40);
   const gap=await wait(()=>read('document.querySelector(".mcp-gap")?.textContent'));
   assert.match(gap,/有\s*8\s*条回执已超出近期保留范围/);
   const samples=[];
   for(let i=0;i<24;i++) {
    const prior=await read(seqExpr);
    const observed=read(`new Promise((resolve,reject)=>{const end=()=>{observer.disconnect();clearTimeout(timer);};const check=()=>{if(${seqExpr}>${prior}){end();resolve(true);}};const observer=new MutationObserver(check);const timer=setTimeout(()=>{end();reject(Error("receipt not rendered"));},2500);observer.observe(document.body,{subtree:true,attributes:true,attributeFilter:["data-receipt-sequence"],childList:true});check();})`);
    const started=performance.now();
    await tool("inspect_asset",{assetId}); await observed;
    samples.push(performance.now()-started);
   }
   samples.sort((a,b)=>a-b);
   console.log(JSON.stringify({status:"PASS",phase:"3.8 native realtime receipts",dir,checks:["40 real MCP reads while display paused","current editor focus unchanged","8 evicted receipts reported on resume","subsequent receipts visible"],observedRequestToDomMs:{count:samples.length,p50:Number(samples[11].toFixed(2)),p95:Number(samples[Math.ceil(samples.length*.95)-1].toFixed(2))}}));
  }
  if (process.argv.includes("--mcp-frames")) {
   const multi="multi-columns.png", multiPath=join(dir,multi);
   const png=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAQAAAAGCAYAAADkOT91AAAAAXNSR0IArs4c6QAAAHFJREFUeAEBZgCZ/wCqAAD/qgAA/wAAqv8AAKr/AKoAAP+qAAD/AACq/wAAqv8AqgAA/6oAAP8AAKr/AACq/wAQIDCAcGBQAACqAP8AqgD/AERVZv+qu8x/AKoA/wCqAP8AAAAAAHMp5f8AqgD/AKoA/7NjJxHwLGdpAAAAAElFTkSuQmCC","base64");
   const timings=JSON.stringify({animation:{width:2,height:3,frametime:2,frames:[3,0,{index:3,time:7}],interpolate:true},fixture_note:{preserveMe:true}});
   await writeFile(multiPath,png);
   await writeFile(multiPath+".mcmeta",timings);
   const scan=await tool("inspect_asset",{assetId:multi,view:"animation"});
   assert.ok(scan.animation);
   const activity=()=>read('document.querySelector("details.mcp-activity > summary")?.textContent');
   await wait(async()=>(await activity())?.includes("读取材质"));
   await tool("audit_assets",{assetId:multi});
   await wait(async()=>(await activity())?.includes("审计材质"));
   const cross=await tool("propose_edit",{assetId:multi,baseRevision:scan.revision,edits:[{x:0,y:3,rgba:[17,34,51,128]},{x:2,y:3,rgba:[5,6,7,255]}]});
   assert.deepEqual(cross.diff.sourceFrames,[2,3]);
   await wait(async()=>(await activity())?.includes("提交候选"));
   assert.match(await read('document.querySelector(".file-title").textContent'),/precise\.png/);
   await wait(()=>read('(()=>{const b=[...document.querySelectorAll(".mcp-item")].find(e=>e.textContent.includes("multi-columns.png"));if(!b||b.disabled)return false;b.click();return true;})()'));
   await wait(()=>click("打开对应材质"));
   await wait(()=>click("预览源帧 F2")).catch(async error=>{
    console.log(await read('({file:document.querySelector(".file-title")?.innerText,dock:document.querySelector(".mcp-dock")?.innerText,notice:document.querySelector(".notice")?.innerText})'));
    throw error;
   });
   await wait(()=>read('document.querySelector(".mcp-preview-banner")?.textContent.includes("源帧 F2")'));
   await writeFile(join(dir,"mcp-unplayed-F2.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
   await wait(()=>click("预览源帧 F3"));
   await wait(()=>read('document.querySelector(".mcp-preview-banner")?.textContent.includes("源帧 F3")'));
   await wait(()=>click("返回画布"));
   assert.deepEqual(await readFile(multiPath),png);
   assert.equal(await readFile(multiPath+".mcmeta","utf8"),timings);
   await writeFile(multiPath,bytes);
   await unlink(multiPath+".mcmeta");
   const refreshed=await tool("inspect_asset",{assetId:multi,view:"summary"});
   assert.ok(refreshed.revision>scan.revision);
   assert.equal(refreshed.width,16);
   assert.equal(refreshed.height,16);
   assert.equal(refreshed.animation,null);
   console.log(JSON.stringify({status:"PASS",phase:"3.6 native physical frames",dir,checks:["actual read, audit and proposal receipts","unplayed F2","repeated F3","incoming proposal preserved foreground asset","read-only preview did not write source","clean external PNG and sidecar replacement returned updated revision and dimensions through existing pipe"]}));
  }
 }
 const ctmOption=process.argv.find(arg=>arg.startsWith("--ctm-root="));
 if (ctmOption) {
  const ctmRoot=resolve(ctmOption.slice("--ctm-root=".length));
  const basePath=join(ctmRoot,"assets/gtceu/textures/block/casings/transparent/cleanroom_glass.png");
  const atlasPath=basePath.replace(/\.png$/,"_ctm.png");
  const sourcePaths=[basePath,basePath+".mcmeta",atlasPath];
  const before=await Promise.all(sourcePaths.map(path=>readFile(path)));
  await wait(()=>click("打开 PNG"));
  await ownPicker(basePath,1148);
  await wait(()=>read('document.querySelector(".view-label")?.textContent.includes("16 × 16")'));
  await wait(()=>read('document.querySelector(".file-title")?.textContent.includes("cleanroom_glass")'));
  await send("Emulation.setDeviceMetricsOverride",{width:1280,height:800,deviceScaleFactor:1,mobile:false});
  await wait(()=>read('innerWidth===1280'));
  if(await read('getComputedStyle(document.querySelector(".inspector")).display==="none"')) await click("查看检查器");
  await wait(()=>read('(()=>{const s=[...document.querySelectorAll("summary")].find(e=>e.textContent.trim()==="连接材质预览"); if(!s)return false;s.click();return true;})()'));
  const canvasSelector='canvas[aria-label="3×3 连接材质预览"]';
  const canvas=JSON.stringify(canvasSelector);
  const edge=await wait(()=>read('(()=>{const c=document.querySelector('+canvas+');if(!c)return false;c.scrollIntoView({block:"center"});const r=c.getBoundingClientRect();return r.width?{x:r.left+32*r.width/48,y:r.top+20.5*r.height/48}:false;})()')).catch(async error=>{
   console.log(await read('({text:document.querySelector(".ctm-pane")?.innerText,width:innerWidth})'));
   throw error;
  });
  for(const type of ["mousePressed","mouseReleased"]) await send("Input.dispatchMouseEvent",{type,...edge,button:"left",clickCount:1});
  const seam=await wait(()=>read('document.querySelector(\'[aria-label="接缝来源"]\')?.textContent'));
  assert.match(seam,/15\s*[,，]\s*4/);
  assert.match(seam,/0\s*[,，]\s*4/);
  await writeFile(join(dir,"ctm-wall.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
  await wait(()=>click("内角"));
  await wait(()=>read('Boolean(document.querySelector('+canvas+'))'));
  await writeFile(join(dir,"ctm-inner.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
  assert.deepEqual(await Promise.all(sourcePaths.map(path=>readFile(path))),before);
  console.log(JSON.stringify({status:"PASS",phase:"3.4 native CTM",dir,checks:["actual GTCEu base and LDLib atlas","shared-edge atlas coordinates verified","explicit preview and inner corner","source PNG and sidecar unchanged"]}));
 }
 console.log(JSON.stringify({status:"PASS",dir,checks:["native save picker","new 16x16 draft","alpha 128 pencil","selection preview/apply","undo/redo","PNG reopened exact","no sidecar"]}));
 }
 if (process.argv.includes("--rescue")) {
  const asset=join(dir,"outside-edit.png"), sidecar=asset+".mcmeta", copy=join(dir,"rescued.png");
  const pixels=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAAGCAYAAADpJ08yAAAAQUlEQVR4AQE2AMn/ABAgMIAQIDCAABAgMIAAAAAAAABQ//8AUP//AABQ//8AUP//AAD/QP8A/0D/AAD/QP8A/0D/t9EU0Wd4R5cAAAAASUVORK5CYII=","base64");
  const meta=JSON.stringify({preserve:{owner:"draft"},animation:{frametime:2,frames:[0,1,{index:0,time:5}]}});
  const changed=JSON.stringify({preserve:{owner:"external"},animation:{frames:[1,0]}});
  await writeFile(asset,pixels); await writeFile(sidecar,meta);
  await writeFile(join(dir,"second.png"),pixels);
  await wait(()=>click("打开 PNG")); await ownPicker(asset,1148);
  await wait(()=>click("播放步 3，源帧 F0，5 tick"));
  await read('(()=>{const t=document.querySelector("[aria-label=当前播放步时长]");t.focus();t.select();})()');
  await send("Input.insertText",{text:"11"});
  await wait(()=>click("设定 tick"));
  await wait(()=>read('Boolean(document.querySelector(".timeline-draft"))'));
  const chooseAsset=(id)=>read('(()=>{const b=document.querySelector('+JSON.stringify('button.asset[title="'+id+'"]')+');if(!b||b.disabled)return false;b.click();return true;})()');
  await wait(()=>chooseAsset("second.png"));
  await wait(()=>read('document.querySelector(".file-title")?.textContent.includes("second.png")'));
  await writeFile(sidecar,changed);
  await wait(()=>chooseAsset("outside-edit.png"));
  await wait(()=>read('document.querySelector(".file-title")?.textContent.includes("outside-edit.png") && Boolean(document.querySelector(".timeline-draft"))'));
  await wait(()=>click("从内存另存草稿")); await ownPicker(copy,1001,"从内存另存草稿");
  await wait(async()=>{try{return JSON.parse(await readFile(copy+".mcmeta","utf8")).animation.frames[2]?.time===11;}catch{return false;}});
  assert.deepEqual(await readFile(copy),pixels);
  assert.equal(JSON.parse(await readFile(copy+".mcmeta","utf8")).preserve.owner,"draft");
  assert.equal(await readFile(sidecar,"utf8"),changed);
  assert.ok(await read('Boolean(document.querySelector(".timeline-draft"))'));
  console.log(JSON.stringify({status:"PASS",phase:"native conflicted-draft rescue",dir,checks:["switch between assets while keeping dirty draft","true external sidecar change","re-enter conflicted draft by explicit asset selection","explicit second native dialog","recovered draft timing and metadata to a new pair","external source and dirty draft unchanged"]}));
 }
 if (process.argv.includes("--versions")) {
  const repo=await mkdtemp(join(tmpdir(),"pixel-versions-native-")), name="versioned.png", asset=join(repo,name);
  const out=join(dir,"merged-candidate.png");
  const base=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAQAAAAGCAYAAADkOT91AAAAAXNSR0IArs4c6QAAAHFJREFUeAEBZgCZ/wCqAAD/qgAA/wAAqv8AAKr/AKoAAP+qAAD/AACq/wAAqv8AqgAA/6oAAP8AAKr/AACq/wAQIDCAcGBQAACqAP8AqgD/AERVZv+qu8x/AKoA/wCqAP8AAAAAAHMp5f8AqgD/AKoA/7NjJxHwLGdpAAAAAElFTkSuQmCC","base64");
  const mine=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAQAAAAGCAYAAADkOT91AAAAAXNSR0IArs4c6QAAADRJREFUeJxjWMXA8B+EGRhWQTBhAUEl44aChAAgm+E/GLuEpv1ftftMPVwABIo1n/6HCQAAtIcnF09iAKIAAAAASUVORK5CYII=","base64");
  const otherPixel=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAQAAAAGCAYAAADkOT91AAAAAXNSR0IArs4c6QAAADRJREFUeJxjWMXA8B+EGRhWQTBhgdC08oaChAAgm+E/GLuEpv1ftftMPVwABIo1n/6HCQAA25Mn46o3vZQAAAAASUVORK5CYII=","base64");
  const metadata=(ticks)=>JSON.stringify({animation:{width:2,height:3,frametime:2,frames:[3,0,{index:3,time:ticks}],interpolate:true},fixture_note:{preserveMe:true}},null,2)+"\n";
  const gitEnv=Object.fromEntries(Object.entries(process.env).filter(([key])=>!key.toUpperCase().startsWith("GIT_")));
  Object.assign(gitEnv,{GIT_CONFIG_NOSYSTEM:"1",GIT_CONFIG_GLOBAL:"NUL",GIT_TEMPLATE_DIR:""});
  async function git(...args) {
   return await new Promise((ok,fail)=>execFile("git",["-c","user.email=qa@example.invalid","-c","user.name=Workbench QA","-c","core.hooksPath=nonexistent-qa-hooks","-c","commit.gpgsign=false",...args],{cwd:repo,env:gitEnv,windowsHide:true,timeout:15000},(e,stdout,stderr)=>e?fail(Error(stderr||e.message)):ok(stdout.trim())));
  }
  async function pair(png,sidecar) { await writeFile(asset,png); await writeFile(asset+".mcmeta",sidecar); }
  async function snapshot(message) { await git("add","--",name,name+".mcmeta"); await git("commit","-qm",message); }
  await git("init","-q","-b","base");
  await pair(base,metadata(7)); await snapshot("Fixture base");
  await git("switch","-qc","mine","base"); await pair(mine,metadata(7)); await snapshot("Mine edits F2");
  await git("switch","-qc","theirs","base"); await pair(base,metadata(9)); await snapshot("Theirs edits timing");
  await git("switch","-qc","collision","base"); await pair(otherPixel,metadata(7)); await snapshot("Collision edits same physical pixel");
  const mineHead=await git("rev-parse","mine"), otherHead=await git("rev-parse","collision");
  const crossLeft=await git("commit-tree","mine^{tree}","-p",mineHead,"-p",otherHead,"-m","Cross left");
  const crossRight=await git("commit-tree","collision^{tree}","-p",otherHead,"-p",mineHead,"-m","Cross right");
  await git("update-ref","refs/heads/cross-left",crossLeft);
  await git("update-ref","refs/heads/cross-right",crossRight);
  assert.equal((await git("merge-base","--all",crossLeft,crossRight)).split(/\r?\n/).length,2);
  await git("switch","-q","mine"); await pair(mine,metadata(11)); // Deliberately uncommitted; comparison must read commit objects.
  const indexBefore=await readFile(join(repo,".git","index"));
  const head=await git("rev-parse","HEAD");
  await wait(()=>click("打开 PNG")); await ownPicker(asset,1148);
  await wait(()=>read('document.querySelector(".file-title")?.textContent.includes("versioned.png")'));
  await wait(()=>click("版本对照"));
  const dialog=()=>read('document.querySelector("#version-title")?.closest("dialog")?.innerText');
  async function selectBranch(label,value) {
   return await read('(()=>{const s=document.querySelector('+JSON.stringify('[aria-label="'+label+'"]')+');if(!s)return false;const o=[...s.options].find(o=>o.textContent.includes('+JSON.stringify(value)+'));if(!o)return false;s.value=o.value;s.dispatchEvent(new Event("change",{bubbles:true}));return true;})()');
  }
  await wait(()=>selectBranch("本方 Git 引用","mine"));
  await wait(()=>selectBranch("对方 Git 引用","theirs"));
  await wait(()=>click("比较版本"));
  await wait(()=>read('[...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="另存候选"&&!b.disabled)'));
  await writeFile(join(dir,"versions-mergeable.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
  await wait(()=>click("另存候选")); await ownPicker(out,1001);
  await wait(async()=>{try{return (await readFile(out+".mcmeta","utf8"))===metadata(9);}catch{return false;}});
  await wait(()=>selectBranch("对方 Git 引用","collision"));
  await wait(()=>click("比较版本"));
  const conflict=await wait(async()=>{const text=await dialog();return text?.includes("冲突 1")?text:false;});
  assert.match(conflict,/F2/);
  assert.match(conflict,/0\s*[,，]\s*3/);
  assert.ok(await read('![...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="另存候选"&&!b.disabled)'));
  await writeFile(join(dir,"versions-conflict.png"),Buffer.from((await send("Page.captureScreenshot",{format:"png"})).data,"base64"));
  await wait(()=>selectBranch("本方 Git 引用","cross-left"));
  await wait(()=>selectBranch("对方 Git 引用","cross-right"));
  await wait(()=>click("比较版本"));
  await wait(async()=>(await dialog())?.includes("仅双向对照"));
  assert.ok(await read('![...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="另存候选"&&!b.disabled)'));
  assert.equal(await git("rev-parse","HEAD"),head);
  assert.deepEqual(await readFile(join(repo,".git","index")),indexBefore);
  assert.deepEqual(await readFile(asset),mine);
  assert.equal(await readFile(asset+".mcmeta","utf8"),metadata(11));
  await wait(()=>click("关闭版本对照"));
  await wait(()=>read('!document.querySelector(".version-dialog[open]")'));
  await wait(()=>click("打开 PNG")); await ownPicker(out,1148);
  await wait(()=>read('document.querySelector(".file-title")?.textContent.includes("merged-candidate.png")'));
  const merged=await read('__TAURI_INTERNALS__.invoke("open_texture",{assetId:"merged-candidate.png"})');
  assert.deepEqual(merged.rgba.slice(48,52),[17,34,51,128]);
  assert.equal(merged.animation.frames.at(-1).time,9);
  await wait(()=>click("版本对照"));
  await wait(()=>read('[...document.querySelectorAll("button[aria-pressed=true]")].some(b=>b.textContent.trim()==="两个 PNG 副本")'));
  await wait(()=>click("选择两个 PNG")); await ownPicker(out,1148,"选择左侧 PNG"); await ownPicker(asset,1148,"选择右侧 PNG");
  await wait(()=>read('document.querySelectorAll(".version-dialog[open] .version-previews > figure").length===2')).catch(async error=>{
   console.log(await dialog()); throw error;
  });
  assert.match(await dialog(),/仅双向对照/);
  assert.ok(await read('![...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="另存候选"&&!b.disabled)'));
  console.log(JSON.stringify({status:"PASS",phase:"3.7 native versions",dir,checks:["real local refs","candidate keeps exact .mcmeta bytes and changed F2 pixels","same-pixel conflict points to F2","two real merge bases allow comparison only","uncommitted worktree and Git index unchanged","two unversioned input copies offer no merge"]}));
 }
}finally{cli?.kill();ws?.close();app.kill();}
