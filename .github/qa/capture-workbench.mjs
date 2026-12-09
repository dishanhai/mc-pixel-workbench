import assert from "node:assert/strict";
import { appendFile, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const mode = process.argv[2];
const wait = async (fn, label) => {
  let last;
  for (let i = 0; i < 80; i++) {
    try { const value = await fn(); if (value) return value; } catch (error) { last = error; }
    await delay(150);
  }
  throw new Error("Timed out: " + label, { cause: last });
};
const endpoint = "http://127.0.0.1:" + process.env.QA_WEBVIEW_PORT + "/json/list";
const target = await wait(async () => {
  const response = await fetch(endpoint);
  const targets = await response.json();
  return targets.find(item => item.type === "page" && /^https?:\/\/tauri\.localhost\/?$/.test(item.url));
}, "exact local app WebView");
assert.match(target.webSocketDebuggerUrl, /^ws:\/\/127\.0\.0\.1:\d+\/devtools\/page\//);

const client = new WebSocket(target.webSocketDebuggerUrl);
const pending = new Map();
let nextId = 0;
client.addEventListener("message", message => {
  const response = JSON.parse(message.data);
  const handler = pending.get(response.id);
  if (!handler) return;
  pending.delete(response.id);
  clearTimeout(handler.timeout);
  if (response.error) handler.reject(new Error(JSON.stringify(response.error)));
  else handler.resolve(response.result);
});
await new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("WebView handshake timeout")), 5000);
  client.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
  client.addEventListener("error", () => { clearTimeout(timer); reject(new Error("WebView handshake failed")); }, { once: true });
});

function call(method, params = {}) {
  const id = ++nextId;
  return new Promise((resolve, reject) => {
    const timeout = setTimeout(() => { pending.delete(id); reject(new Error("Timed out: " + method)); }, 5000);
    pending.set(id, { resolve, reject, timeout });
    client.send(JSON.stringify({ id, method, params }));
  });
}

async function js(expression) {
  const reply = await call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (reply.exceptionDetails) throw new Error(reply.exceptionDetails.exception?.description ?? reply.exceptionDetails.text);
  return reply.result.value;
}

async function shot(filename) {
  await js("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))");
  const { data } = await call("Page.captureScreenshot", { format: "png", captureBeyondViewport: false, fromSurface: true });
  const png = Buffer.from(data, "base64");
  assert.equal(png.toString("hex", 0, 8), "89504e470d0a1a0a");
  assert.ok(png.length > 5000);
  const destination = join(process.env.QA_OUTPUT, filename);
  await writeFile(destination, png);
  console.log("Captured actual app client area:", filename, png.readUInt32BE(16), "x", png.readUInt32BE(20));
}

async function click(selector) {
  const coords = await js("(() => { const button=document.querySelector(" + JSON.stringify(selector) + "); if (!button || button.disabled) return null; const r=button.getBoundingClientRect(); return { x:r.x+r.width/2, y:r.y+r.height/2 }; })()");
  assert.ok(coords, "button not enabled: " + selector);
  await call("Input.dispatchMouseEvent", { type: "mousePressed", ...coords, button: "left", buttons: 1, clickCount: 1 });
  await call("Input.dispatchMouseEvent", { type: "mouseReleased", ...coords, button: "left", buttons: 0, clickCount: 1 });
}

async function stroke(y) {
  const endpoints = await js("(() => { const c=document.querySelector('.pixel-canvas'); const r=c.getBoundingClientRect(); const dpr=devicePixelRatio; const pad=Math.max(2,Math.round(56*dpr)); const scale=Math.max(1,Math.min(128,Math.floor(Math.min((c.width-pad)/16,(c.height-pad)/16)))); const originX=Math.round((c.width-16*scale)/2); const originY=Math.round((c.height-16*scale)/2); return [3,6].map(x=>({x:r.left+(originX+(x+.5)*scale)*r.width/c.width,y:r.top+(originY+(" + y + "+.5)*scale)*r.height/c.height})); })()");
  await call("Input.dispatchMouseEvent", { type: "mousePressed", ...endpoints[0], button: "left", buttons: 1, clickCount: 1 });
  await call("Input.dispatchMouseEvent", { type: "mouseMoved", ...endpoints[1], buttons: 1 });
  await call("Input.dispatchMouseEvent", { type: "mouseReleased", ...endpoints[1], button: "left", buttons: 0, clickCount: 1 });
}
const status = (label) => wait(() => js("document.querySelector('.status-line').textContent.includes(" + JSON.stringify(label) + ")"), label);

try {
  await wait(() => js("document.querySelector('.brand h1')?.textContent === '像素工坊'"), "rendered installed workbench");
  if (mode === "welcome") {
    await wait(() => js("Boolean(document.querySelector('.welcome .btn'))"), "welcome view");
    await shot("01-welcome-windows-vm.png");
  } else if (mode === "picker") {
    await click(".welcome .btn");
  } else if (mode === "texture") {
    await wait(() => js("document.querySelector('.file-title strong')?.textContent === 'lumen_lamp.png' && document.querySelectorAll('.frame-strip button').length === 3"), "fixture and all three animation frames");
    await shot("02-animated-texture-windows-vm.png");

    const pngPath = process.env.QA_TEXTURE;
    const original = await readFile(pngPath);
    const metadata = await readFile(pngPath + ".mcmeta");
    await click('button[aria-label="播放动画预览"]');
    await wait(() => js("Array.from(document.querySelectorAll('.frame')).findIndex(x=>x.classList.contains('playing')) > 0"), "displayed animation advances");
    await click('button[aria-label="暂停动画预览"]');

    await stroke(5);
    await status("笔触完成");
    assert.deepEqual(await readFile(pngPath), original);
    await click('button[aria-label="显示磁盘对比区域"]');
    await shot("03-brush-and-diff-windows-vm.png");
    await click('button[aria-label="撤销"]');
    await status("撤销完成");
    assert.equal(await js("document.querySelector('.project-actions .primary').disabled"), true);
    await click('button[aria-label="重做"]');
    await status("重做完成");
    await click(".project-actions .primary");
    await status("已保存到磁盘");
    const saved = await readFile(pngPath);
    assert.notDeepEqual(saved, original);
    assert.deepEqual(await readFile(pngPath + ".mcmeta"), metadata);
    await click('button[title^="橡皮"]');
    await stroke(5);
    await status("笔触完成");
    await appendFile(pngPath + ".mcmeta", "\n");
    await click(".project-actions .primary");
    await wait(() => js("document.querySelector('.notice')?.textContent.includes('磁盘文件已变更')"), "visible external-change rejection");
    assert.deepEqual(await readFile(pngPath), saved);
    console.log("PASS: Native installed app loaded real PNG and timed animation; actual brush, undo, redo, explicit save, eraser, and external conflict; disk preserved until save and conflict protects draft.");
  } else {
    throw new Error("Unrecognized QA command: " + mode);
  }
} finally { client.close(); }
