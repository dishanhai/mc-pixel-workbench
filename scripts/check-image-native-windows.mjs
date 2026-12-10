// Windows native smoke of the embedded debug EXE. Uses a temporary workspace and isolated WebView2 profile.

import { spawn, execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, writeFile, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createServer } from "node:net";
import assert from "node:assert/strict";
const dir=await mkdtemp(join(tmpdir(),"pixel-v31-native-"));
const file=join(dir,"precise.png");
const reserve=createServer();reserve.listen(0,"127.0.0.1");await once(reserve,"listening");const port=reserve.address().port;await new Promise(r=>reserve.close(r));
const app=spawn(resolve("apps/desktop/src-tauri/target/debug/mc-pixel-workbench-desktop.exe"),[],{windowsHide:true,stdio:"ignore",env:{...process.env,WEBVIEW2_USER_DATA_FOLDER:join(dir,"profile"),WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port="+port}});
let ws;
async function wait(check,t=8000){const end=Date.now()+t;while(Date.now()<end){try{const v=await check();if(v)return v;}catch{} await new Promise(r=>setTimeout(r,55));} throw Error("timeout "+check);}
try{
 const tab=await wait(async()=> (await (await fetch("http://127.0.0.1:"+port+"/json/list")).json()).find(t=>t.type==="page"),15000);
 ws=new WebSocket(tab.webSocketDebuggerUrl);await once(ws,"open");
 const pending=new Map();let seq=0;
 ws.onmessage=({data})=>{const d=JSON.parse(data),p=pending.get(d.id);if(p){pending.delete(d.id);d.error?p[1](d.error):p[0](d.result);}};
 const send=(method,params={})=>new Promise((resolve,reject)=>{const id=++seq;pending.set(id,[resolve,reject]);ws.send(JSON.stringify({id,method,params}));});
 async function read(expression){const r=await send("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value;}
 const click=label=>read('(()=>{const b=[...document.querySelectorAll("button")].find(b=>b.textContent.trim()==='+JSON.stringify(label)+'||b.getAttribute("aria-label")==='+JSON.stringify(label)+'); if(!b||b.disabled)return false;b.click();return true;})()');
 async function ownPicker(file){
 const ps = [
 '$ErrorActionPreference="Stop"; Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;',
 '$pidOwn='+app.pid+';$fixture='+JSON.stringify(file).replaceAll("\\\\","\\")+';',
 'Add-Type -TypeDefinition @\'',
 'using System; using System.Text; using System.Runtime.InteropServices;',
 'public static class OwnPicker {',
 ' public delegate bool EnumChild(IntPtr handle, IntPtr data);',
 ' [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumChild fn,IntPtr data);',
 ' [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);',
 ' [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hwnd,StringBuilder name,int max);',
 ' [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hwnd,uint msg,IntPtr w,string text);',
 ' [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr w,IntPtr l);',
 ' public static bool Open(IntPtr h, string path) {',
 ' IntPtr name=IntPtr.Zero, open=IntPtr.Zero;',
 ' EnumChildWindows(h,(w,d)=>{ var cls=new StringBuilder(128);GetClassName(w,cls,128);int id=GetDlgCtrlID(w); ',
 ' if(cls.ToString()=="Edit" && (id==1148 || id==1001))name=w; if(cls.ToString()=="Button" && id==1)open=w;return true;',
 ' },IntPtr.Zero);',
 ' if(name==IntPtr.Zero || open==IntPtr.Zero)return false;',
 ' SendMessage(name,12,IntPtr.Zero,path);return PostMessage(open,245,IntPtr.Zero,IntPtr.Zero);',
 ' }}',
 "'@",
 '$R=[System.Windows.Automation.AutomationElement];$S=[System.Windows.Automation.TreeScope];$P=[System.Windows.Automation.PropertyCondition];',
 '$until=(Get-Date).AddSeconds(12); do {',
 ' foreach($w in $R::RootElement.FindAll($S::Children,$P::new($R::ProcessIdProperty,$pidOwn))){',
 '  if($w.Current.ClassName -eq "#32770" -and [OwnPicker]::Open([IntPtr]$w.Current.NativeWindowHandle,$fixture)){exit 0}',
 ' } Start-Sleep -Milliseconds 150;',
 '} while((Get-Date) -lt $until); exit 6;'
 ].join("\n");
 await new Promise((ok,bad)=>execFile("powershell.exe",["-NoProfile","-EncodedCommand",Buffer.from(ps,"utf16le").toString("base64")],{windowsHide:true,timeout:18500},(e,stdout,stderr)=>e?bad(Error("Native picker exit "+e.code+" "+stdout.slice(0,2500)+" "+stderr)):ok(stdout)));
 }
 await wait(()=>read('Boolean(document.querySelector("h1"))'));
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
 console.log(JSON.stringify({status:"PASS",dir,checks:["native save picker","new 16x16 draft","alpha 128 pencil","selection preview/apply","undo/redo","PNG reopened exact","no sidecar"]}));
}finally{ws?.close();app.kill();}
