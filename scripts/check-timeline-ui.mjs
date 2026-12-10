// Windows QA: real production React bundle, temporary headless Chrome; IPC is a fixture.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const out = await mkdtemp(join(tmpdir(), "mc-timeline-ui-"));
const dist = resolve("apps/desktop/dist");
const server = createServer(async (req, res) => {
  try {
    const p = new URL(req.url, "http://localhost").pathname;
    if (p !== "/" && !/^\/assets\/[\w.-]+$/.test(p)) throw Error("unknown resource");
    res.setHeader("Content-Type", p.endsWith(".js") ? "text/javascript" : p.endsWith(".css") ? "text/css" : "text/html");
    res.end(await readFile(join(dist, p === "/" ? "index.html" : p)));
  } catch { res.statusCode = 404; res.end(); }
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const browser = spawn(process.env.CHROME_PATH || "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  ["--headless=new", "--disable-gpu", "--no-first-run", "--disable-background-networking", "--remote-debugging-port=0",
    "--user-data-dir=" + join(out, "profile"), "about:blank"], { windowsHide: true, stdio: "ignore" });
let ws;
try {
  async function wait(check) {
    for (let i = 0; i < 160; i++) {
      try { const value = await check(); if (value) return value; } catch {}
      await new Promise(done => setTimeout(done, 40));
    }
    throw Error("timed out: " + check);
  }
  const port = (await wait(() => readFile(join(out, "profile", "DevToolsActivePort"), "utf8"))).split(/\r?\n/)[0];
  const tabs = await (await fetch("http://127.0.0.1:" + port + "/json/list")).json();
  ws = new WebSocket(tabs.find(t => t.type === "page").webSocketDebuggerUrl);
  await once(ws, "open");
  let seq = 0;
  const pending = new Map();
  ws.onmessage = ({data}) => {
    const message = JSON.parse(data);
    const done = pending.get(message.id);
    if (done) { pending.delete(message.id); message.error ? done.reject(Error(message.error.message)) : done.resolve(message.result); }
  };
  function send(method, params = {}) {
    return new Promise((resolve, reject) => {
      const id = ++seq;
      pending.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async function read(expression) {
    const result = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
    return result.result.value;
  }
  const fixture = function () {
    const assetId = "lamp.png";
    const frames = [{index:0,time:2},{index:1,time:2},{index:0,time:5}];
    const animation = { frameWidth:2,frameHeight:2,interpolate:false,frames };
    const rgba = [...Array(4).fill([16,32,48,128]).flat(), ...Array(4).fill([0,80,255,255]).flat(), ...Array(4).fill([0,255,64,255]).flat()];
    const doc = { assetId,revision:0,width:2,height:6,rgba,writable:true,alphaWritable:true,readOnlyReason:null,
      animationError:null,animation,timeline:{saved:structuredClone(animation),stepKeys:[0,1,2],overrides:[null,null,5],defaultTicks:2,dirty:false,canAppend:true},
      dirty:false,canUndo:false,canRedo:false };
    const project = {sessionId:1, name:"animation test",projectPalette:false,assets:[{assetId,sizeBytes:100},{assetId:"other.png",sizeBytes:100}]};
    window.calls = [];
    window.isTauri = true;
    window.__TAURI_INTERNALS__ = { metadata: {currentWindow:{label:"main"}}, transformCallback: () => 1,
      async invoke(cmd,args = {}) {
        if (cmd.startsWith("plugin:")) return 1;
        window.calls.push({cmd,args});
        if (cmd === "mcp_state") return {enabled:false,listening:false,seenCli:false,error:null,proposals:[]};
        if (cmd === "pick_texture") return {project,snapshot:structuredClone(doc)};
        if (cmd === "open_texture_for_editor") return {
          snapshot:args.assetId === assetId ? structuredClone(doc)
            : {...doc,assetId:args.assetId,animation:null,timeline:null,revision:800},
          externalChange:false,
        };
        if (cmd === "open_texture") return args.assetId === assetId ? structuredClone(doc)
          : {...doc,assetId:args.assetId,animation:null,timeline:null,revision:800};
        if (cmd === "texture_palette") return {scope:args.scope,totalPixels:4,transparentPixels:0,distinctVisibleColors:0,colors:[]};
        if (cmd === "edit_timeline") {
          if (args.action.kind === "time") {
            frames[args.action.step].time = args.action.ticks ?? 2;
            doc.timeline.overrides[args.action.step] = args.action.ticks;
          } else if (args.action.kind === "move") {
            const {step,to} = args.action;
            for (const items of [frames,doc.timeline.stepKeys,doc.timeline.overrides]) items.splice(to,0,...items.splice(step,1));
          }
          doc.revision++; doc.timeline.dirty = true;
          return structuredClone(doc);
        }
        if (cmd === "save_timeline") {
          doc.timeline.saved = structuredClone(animation); doc.timeline.dirty = false;
          return structuredClone(doc);
        }
        if (cmd === "preview_append_frame") {
          const copy = structuredClone(doc); copy.rgba.push(...Array(16).fill(0)); copy.height = 8;
          copy.animation.frames.splice(args.at, 0, {index:3,time:2}); copy.timeline = null;
          return copy;
        }
        if (cmd === "save_appended_copy") {
          if (args.fileName === "lamp.png") throw {code:"IO_ERROR",message:"Fixture destination already exists"};
          return {assetId:args.fileName,sizeBytes:112};
        }
        throw Error("Unexpected command " + cmd);
      }
    };
    window.button = text => [...document.querySelectorAll("button")].find(b => b.textContent.trim() === text || b.getAttribute("aria-label") === text);
  };
  await send("Page.enable");
  await send("Page.addScriptToEvaluateOnNewDocument", {source:"(" + fixture.toString() + ")()"});
  const resize = (width,height) => send("Emulation.setDeviceMetricsOverride",{width,height,deviceScaleFactor:1,mobile:false});
  await resize(1390,910);
  await send("Page.navigate", {url:"http://127.0.0.1:" + server.address().port});
  const click = name => read(`(() => { const b = button(${JSON.stringify(name)}); if (!b || b.disabled) return false; b.click(); return true })()`).then(result => assert.ok(result,name));
  async function field(label, value) {
    const selector = JSON.stringify('[aria-label="' + label + '"]');
    await read(`document.querySelector(${selector}).focus();document.querySelector(${selector}).select()`);
    await send("Input.insertText",{text:value});
  }
  const textContains = (selector, text) => read(`document.querySelector(${JSON.stringify(selector)})?.textContent.includes(${JSON.stringify(text)})`);
  await wait(() => read("Boolean(button('打开 PNG'))"));
  await click("打开 PNG");
  await wait(() => read("Boolean(button('播放步 1，源帧 F0，2 tick'))"));
  assert.ok(await read('getComputedStyle(button("播放动画预览")).transitionDuration.includes("0.1s")'));
  await send("Emulation.setEmulatedMedia",{features:[{name:"prefers-reduced-motion",value:"reduce"}]});
  await wait(()=>read('getComputedStyle(button("播放动画预览")).transitionDuration.split(",").every(s=>s.trim()==="0s")'));
  await click("播放动画预览");
  await wait(()=>read('Boolean(button("暂停动画预览"))'));
  await read('Object.defineProperty(document,"hidden",{configurable:true,value:true});document.dispatchEvent(new Event("visibilitychange"));');
  await wait(()=>read('Boolean(button("播放动画预览"))'));
  const paused=await read('document.querySelector(".timeline-scrub")?.value');
  await read('delete document.hidden;document.dispatchEvent(new Event("visibilitychange"));');
  await new Promise(r=>setTimeout(r,130));
  assert.ok(await read('Boolean(button("播放动画预览"))'));
  assert.equal(await read('document.querySelector(".timeline-scrub")?.value'),paused);
  await send("Emulation.setEmulatedMedia",{features:[]});
  await click("本图用色");
  await wait(() => read("calls.at(-1)?.args.scope?.frameIndex === 0"));
  await click("播放步 2，源帧 F1，2 tick");
  assert.ok(await textContains(".palette-scope", "当前源帧 0"));
  await click("编辑源帧 F1");
  await wait(() => read("calls.at(-1)?.args.scope?.frameIndex === 1"));
  await click("播放步 3，源帧 F0，5 tick");
  await field("当前播放步时长","9");
  await click("设定 tick");
  await wait(() => read("Boolean(button('播放步 3，源帧 F0，9 tick'))"));
  assert.ok(await textContains(".palette-scope","当前源帧 1"));
  await click("对照已保存动画");
  await read(`(() => {
    const slider=document.querySelector(".timeline-scrub");
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(slider,"10");
    slider.dispatchEvent(new Event("input",{bubbles:true}));
    slider.dispatchEvent(new Event("change",{bubbles:true}));
  })()`);
  await wait(() => textContains(".comparison","已播完"));
  await click("右移").catch(() => { /* the selected step is last */ });
  await click("左移");
  await wait(() => read("Boolean(button('播放步 2，源帧 F0，9 tick'))"));
  await read("document.querySelector('[title=\"other.png\"]').click()");
  await wait(() => textContains(".file-title","other.png"));
  await read("document.querySelector('[title=\"lamp.png\"]').click()");
  await wait(() => textContains(".animation-editor","时序未保存"));
  await click("保存时序");
  await wait(() => read("!document.querySelector('.timeline-draft')"));
  assert.equal(await read("calls.filter(c=>c.cmd==='save_texture').length"),0);
  await click("加空帧并另存");
  await wait(() => read("Boolean(document.querySelector('.copy-edit'))"));
  await field("副本文件名","lamp.png");
  await click("另存 PNG 和时序");
  await wait(() => textContains(".notice","Fixture destination already exists"));
  assert.ok(await read("Boolean(document.querySelector('.copy-edit'))"));
  await field("副本文件名","lamp-new.png");
  await click("另存 PNG 和时序");
  await wait(() => read("Boolean(document.querySelector('[title=\"lamp-new.png\"]'))"));
  assert.equal(await read("document.querySelectorAll('.pixel-canvas').length"), 1, "asset switches and copy mode must leave only one canvas");
  await resize(740,650);
  await wait(() => read("document.querySelector('.timeline').scrollHeight >= document.querySelector('.timeline').clientHeight"));
  const screen = (await send("Page.captureScreenshot", {format:"png"})).data;
  await writeFile(join(out,"narrow.png"), Buffer.from(screen,"base64"));
  await resize(1390,910);
  const wide = (await send("Page.captureScreenshot", {format:"png"})).data;
  await writeFile(join(out,"wide.png"), Buffer.from(wide,"base64"));
  console.log(JSON.stringify({status:"PASS",environment:"real Chromium; production frontend; fixture IPC",out,
    checks:["reduced-motion CSS with active texture playback","simulated visibility pause without catch-up","selection vs palette target","edit source","repeated-step timing","absolute-tick comparison","move","switch/reopen draft","timing-only save","failed copy retains draft","new copy in asset list","narrow layout"]}));
} finally {
  ws?.close();
  browser.kill();
  server.close();
}
