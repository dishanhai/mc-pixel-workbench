// Windows native smoke of the embedded debug EXE. Uses a temporary workspace and isolated WebView2 profile.

import { spawn, execFile } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, writeFile, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createServer } from "node:net";
import assert from "node:assert/strict";
const dir=await mkdtemp(join(tmpdir(),"pixel-v30-native-"));
const file=join(dir,"probe.png");
const png=Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAAGCAYAAADpJ08yAAAAQUlEQVR4AQE2AMn/ABAgMIAQIDCAABAgMIAAAAAAAABQ//8AUP//AABQ//8AUP//AAD/QP8A/0D/AAD/QP8A/0D/t9EU0Wd4R5cAAAAASUVORK5CYII=","base64");
const meta=JSON.stringify({animation:{frametime:2,frames:[0,1,{index:0,time:5,tag:"keep"}]},fixture_note:{keep:true}});
await writeFile(file,png); await writeFile(file+".mcmeta",meta);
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
 await wait(()=>read('Boolean(document.querySelector("h1"))'));
 assert.equal(await read('__TAURI_INTERNALS__.invoke("open_texture",{assetId:"nonexistent.png"}).catch(e=>e.code)'),"NO_WORKSPACE");
 console.log(JSON.stringify({phase:"native startup",pid:app.pid,dir}));
 assert.ok(await click("打开 PNG"));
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
 ' EnumChildWindows(h,(w,d)=>{ var cls=new StringBuilder(128);GetClassName(w,cls,128);int id=GetDlgCtrlID(w);',
 ' if(cls.ToString()=="Edit" && id==1148)name=w; if(cls.ToString()=="Button" && id==1)open=w;return true;',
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
 const picker=await new Promise((ok,bad)=>execFile("powershell.exe",["-NoProfile","-EncodedCommand",Buffer.from(ps,"utf16le").toString("base64")],{windowsHide:true,timeout:18500},(e,stdout,stderr)=>e?bad(Error("Native picker exit "+e.code+" "+stdout.slice(0,2500)+" "+stderr)):ok(stdout)));
 await wait(()=>read('Boolean(document.querySelector(".animation-editor"))')).catch(async e=>{ console.log(await read('document.querySelector(".notice")?.textContent ?? document.querySelector("footer")?.textContent')); throw e;});
 assert.ok(await click("播放步 3，源帧 F0，5 tick"));
 await read('const t=document.querySelector("[aria-label=当前播放步时长]");t.focus();t.select()');
 await send("Input.insertText",{text:"11"});
 assert.ok(await click("设定 tick"));
 await wait(()=>read('document.querySelector(".timeline-draft")?.textContent'));
 assert.equal(await readFile(file+".mcmeta","utf8"),meta);
 assert.ok(await click("保存时序"));
 await wait(async()=>JSON.parse(await readFile(file+".mcmeta","utf8")).animation.frames[2].time===11);
 assert.deepEqual(await readFile(file),png);
 assert.deepEqual(JSON.parse(await readFile(file+".mcmeta","utf8")).animation.frames[2],{index:0,time:11,tag:"keep"});
 // Disk publication can finish before the native response re-enables the toolbar.
 await wait(()=>read('[...document.querySelectorAll("button")].some(b=>b.textContent.trim()==="加空帧并另存" && !b.disabled)'));
 assert.ok(await click("加空帧并另存"));
 await wait(()=>read('Boolean(document.querySelector(".copy-edit"))'));
 assert.ok(await click("另存 PNG 和时序"));
 const copy=join(dir,"probe_animated.png");
 const next=await wait(async()=>JSON.parse(await readFile(copy+".mcmeta","utf8")));
 assert.deepEqual(next.animation.frames,[0,1,{index:0,time:11,tag:"keep"},3]);
 assert.equal((await readFile(copy)).readUInt32BE(20),8);
 assert.deepEqual(await readFile(file),png);
 await wait(()=>read('!document.querySelector(".copy-edit")'));
 const shot=(await send("Page.captureScreenshot",{format:"png"})).data;
 await writeFile(join(dir,"native-editor.png"),Buffer.from(shot,"base64"));
 console.log(JSON.stringify({status:"PASS",dir,checks:["native startup","native picker","individual duration","PNG unchanged","unknown field retained","appended paired PNG and metadata"]}));
}finally{ws?.close();app.kill();}
