import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, dirname, isAbsolute, join, normalize, resolve, sep } from 'node:path';
import { createInterface } from 'node:readline';

const [exe, sourceRoot, relativePng] = process.argv.slice(2);
if (!exe || !sourceRoot || !relativePng) throw Error('usage: node scripts/smoke-mcp.mjs <mc-pixel.exe> <pack> <relative.png>');
const relative = normalize(relativePng);
if (isAbsolute(relative) || relative.split(sep)[0] === '..' || !relative.endsWith('.png')) {
  throw Error('Expected a pack-relative PNG path.');
}

const root = await mkdtemp(join(tmpdir(), 'mc-pixel-smoke-'));
const file = join(root, relative);
const original = resolve(sourceRoot, relative);
const children = new Set();

function session(allowSave) {
  const child = spawn(resolve(exe), ['mcp', '--headless', root, ...(allowSave ? ['--allow-save'] : [])], { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true });
  children.add(child);
  child.stderr.on('data', chunk => process.stderr.write(chunk));
  const lines = createInterface({ input: child.stdout });
  const pending = new Map();
  let id = 0;
  let failure;
  function abort(error) {
    failure = error;
    for (const { reject, timer } of pending.values()) { clearTimeout(timer); reject(error); }
    pending.clear();
  }
  const closed = new Promise(resolveClose => child.once('close', (code) => {
    children.delete(child);
    abort(Error('MCP process exited with status ' + code));
    resolveClose(code);
  }));
  child.on('error', abort);
  child.stdin.on('error', abort);
  lines.on('line', (line) => {
    try {
      const message = JSON.parse(line);
      const request = pending.get(message.id);
      if (!request) return;
      pending.delete(message.id);
      clearTimeout(request.timer);
      if (message.error) request.reject(Error(JSON.stringify(message.error)));
      else request.resolve(message.result);
    } catch (error) { abort(error); }
  });
  function send(method, params, notify = false) {
    if (failure) return Promise.reject(failure);
    const key = ++id;
    const line = JSON.stringify({ jsonrpc: '2.0', ...(notify ? {} : { id: key }), method, params }) + '\n';
    if (notify) { child.stdin.write(line); return Promise.resolve(); }
    return new Promise((resolveRequest, reject) => {
      const timer = setTimeout(() => { pending.delete(key); reject(Error(method + ' timed out')); }, 15000);
      pending.set(key, { resolve: resolveRequest, reject, timer });
      child.stdin.write(line);
    });
  }
  return {
    async init() {
      const server = await send('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'mc-pixel-smoke', version: '0.1.0' } });
      await send('notifications/initialized', undefined, true);
      assert.ok(server.capabilities.tools);
      return (await send('tools/list', {})).tools.map(tool => tool.name);
    },
    async call(name, args, error = false) {
      const result = await send('tools/call', { name, arguments: args });
      assert.equal(Boolean(result.isError), error, JSON.stringify(result.structuredContent ?? result.content));
      return result.structuredContent ?? JSON.parse(result.content.find(item => item.type === 'text').text);
    },
    async close() {
      child.stdin.end();
      const timer = setTimeout(() => child.kill(), 3000);
      try { await closed; } finally { clearTimeout(timer); }
    },
  };
}

function assetId(entry) { return entry.assetId ?? entry.id; }

try {
  await mkdir(dirname(file), { recursive: true });
  await copyFile(original, file);
  await copyFile(original + '.mcmeta', file + '.mcmeta');
  const pngBefore = await readFile(original);
  const metaBefore = await readFile(original + '.mcmeta');
  let inspected;
  let id;
  const draft = session(false);
  try {
    const tools = await draft.init();
    assert.deepEqual(tools.sort(), ['audit_assets', 'commit_edit', 'inspect_asset', 'list_assets', 'propose_edit']);
    const result = await draft.call('list_assets', {});
    assert.equal(result.assets.length, 1);
    id = assetId(result.assets[0]);
    assert.equal(typeof id, 'string');
    inspected = await draft.call('inspect_asset', { assetId: id, view: 'animation' });
    assert.ok(inspected.animation, 'The real animation sidecar was not decoded');
    const edit = await draft.call('propose_edit', { assetId: id, baseRevision: inspected.revision, edits: [{ x: 0, y: 0, rgba: [255, 1, 198, 255] }] });
    assert.ok(edit.proposalId);
    assert.deepEqual(await readFile(file), pngBefore);
    await draft.call('audit_assets', { assetId: id, proposalId: edit.proposalId });
    await draft.call('commit_edit', { proposalId: edit.proposalId, target: 'draft' });
    await draft.call('commit_edit', { proposalId: edit.proposalId, target: 'disk' }, true);
    assert.deepEqual(await readFile(file), pngBefore);
  } finally { await draft.close(); }
  const save = session(true);
  try {
    await save.init();
    const current = await save.call('inspect_asset', { assetId: id });
    const edit = await save.call('propose_edit', { assetId: id, baseRevision: current.revision, edits: [{ x: 0, y: 0, rgba: [255, 1, 198, 255] }] });
    await save.call('commit_edit', { proposalId: edit.proposalId, target: 'draft' });
    await save.call('commit_edit', { proposalId: edit.proposalId, target: 'disk' });
    assert.notDeepEqual(await readFile(file), pngBefore);
    assert.deepEqual(await readFile(file + '.mcmeta'), metaBefore);
    assert.deepEqual(await readFile(original), pngBefore);
    assert.deepEqual(await readFile(original + '.mcmeta'), metaBefore);
  } finally { await save.close(); }
  const reopen = session(true);
  try {
    await reopen.init();
    const saved = await reopen.call('inspect_asset', { assetId: id, view: 'animation' });
    assert.deepEqual(saved.animation, inspected.animation);
    const edit = await reopen.call('propose_edit', { assetId: id, baseRevision: saved.revision, edits: [{ x: 1, y: 0, rgba: [4, 42, 200, 255] }] });
    await reopen.call('commit_edit', { proposalId: edit.proposalId, target: 'draft' });
    const preserved = await readFile(file);
    await writeFile(file + '.mcmeta', Buffer.concat([metaBefore, Buffer.from(' ')]));
    const conflict = await reopen.call('commit_edit', { proposalId: edit.proposalId, target: 'disk' }, true);
    assert.equal(conflict.code, 'EXTERNAL_CHANGE');
    assert.deepEqual(await readFile(file), preserved);
  } finally { await reopen.close(); }
  console.log('PASS: stdio MCP, preview, audit, draft, write gating, save/reopen, source and animation intact (' + basename(relative) + ')');
} finally {
  for (const child of children) child.kill();
  await rm(root, { recursive: true, force: true });
}