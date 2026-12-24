import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { serveGame, startMcp } from './voxel-browser.mjs';

const deps = process.env.VOXEL_TEST_DEPS;
test('hosted MCP advertises only callable browser operations and scoped arguments', {
  skip: !deps && 'set VOXEL_TEST_DEPS to the pinned offline Playwright dependencies',
  timeout: 60000,
}, async () => {
  const workspace = await mkdtemp(join(tmpdir(), 'voxel-scope-'));
  const signal = AbortSignal.timeout(45000);
  let game, mcp;
  try {
    await writeFile(join(workspace, 'index.html'), '<title>Loopback scope check</title>');
    game = await serveGame(workspace, resolve(deps));
    const { origin } = game;
    let shot;
    mcp = await startMcp({ deps: resolve(deps), workspace, output: workspace, origin, signal,
      log() {}, retain(name, png) { shot = [name, png.subarray(1, 4).toString()]; } });
    let session, seq = 0;
    async function rpc(method, params) {
      const id = method.startsWith('notifications/') ? undefined : ++seq;
      const response = await fetch(mcp.url, { method: 'POST', signal, headers: {
        'Content-Type': 'application/json', Accept: 'application/json, text/event-stream',
        ...(session ? { 'Mcp-Session-Id': session, 'MCP-Protocol-Version': '2025-03-26' } : {}),
      }, body: JSON.stringify({ jsonrpc: '2.0', id, method, params }) });
      assert.ok(response.ok);
      session ??= response.headers.get('mcp-session-id');
      const text = await response.text();
      if (id == null) return;
      const reply = JSON.parse(text.match(/^data:\s*(\{.*\})$/m)?.[1] ?? text);
      assert.equal(reply.id, id);
      return reply;
    }
    await rpc('initialize', { protocolVersion: '2025-03-26', capabilities: {}, clientInfo: { name: 'scope-test', version: '1' } });
    await rpc('notifications/initialized');
    const { result: { tools } } = await rpc('tools/list');
    const schemas = new Map(tools.map(t => [t.name, t.inputSchema]));
    for (const name of ['browser_find', 'browser_evaluate', 'browser_run_code_unsafe', 'browser_file_upload']) {
      assert.ok(!schemas.has(name), `unexpected advertisement: ${name}`);
    }
    assert.deepEqual(mcp.calls.find(c => c.method === 'tools/list').tools, [...schemas.keys()]);
    const nav = schemas.get('browser_navigate'), capture = schemas.get('browser_take_screenshot');
    assert.deepEqual(nav.properties.url.enum, [origin, `${origin}/`]);
    assert.deepEqual(schemas.get('browser_tabs').properties.url.enum, nav.properties.url.enum);
    assert.ok(!schemas.get('browser_snapshot').properties.filename);
    assert.deepEqual(capture.properties.type.enum, ['png']);
    assert.ok(capture.required.includes('filename'));
    assert.deepEqual(capture.properties.filename.enum, ['01-before.png', '02-built.png', '03-reset.png']);
    const call = (name, args) => rpc('tools/call', { name, arguments: args });
    for (const [name, args] of [
      ['browser_find', { text: 'loopback' }], ['browser_evaluate', { function: '() => 1' }],
      ['browser_navigate', { url: `${origin}/other` }], ['browser_tabs', { action: 'new', url: `${origin}/other` }],
      ['browser_take_screenshot', {}], ['browser_take_screenshot', { filename: 'other.png' }],
      ['browser_take_screenshot', { filename: '01-before.png', type: 'jpeg' }], ['browser_snapshot', { filename: 'other.txt' }],
    ]) assert.equal((await call(name, args)).error?.code, -32602, name);
    for (const [name, args] of [['browser_navigate', { url: `${origin}/` }],
      ['browser_take_screenshot', { type: 'png', filename: '01-before.png' }], ['browser_close', {}]]) {
      const { result } = await call(name, args);
      assert.ok(result && !result.isError, name);
    }
    assert.deepEqual(shot, ['01-before.png', 'PNG']);
  } finally {
    await Promise.all([mcp?.close(), game?.close()]);
    await rm(workspace, { recursive: true, force: true });
  }
});
