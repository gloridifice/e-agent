import assert from 'node:assert/strict';
import { channel } from 'node:diagnostics_channel';
import { linkSync, readdirSync, rmdirSync, rmSync, symlinkSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import test from 'node:test';
import { serveGame, startMcp } from './voxel-browser.mjs';

const deps = process.env.VOXEL_TEST_DEPS;
test('hosted MCP scopes operations and archives each named screenshot outside the workspace', {
  skip: !deps && 'set VOXEL_TEST_DEPS to the pinned offline Playwright dependencies',
  timeout: 60000,
}, async () => {
  const root = await mkdtemp(join(tmpdir(), 'voxel-scope-'));
  const workspace = join(root, 'work'), output = join(root, 'browser');
  const signal = AbortSignal.timeout(45000);
  let game, mcp;
  try {
    await mkdir(workspace);
    await mkdir(output);
    await writeFile(join(workspace, 'index.html'), '<title>Loopback scope check</title><body style="background:blue">');
    const before = '01-before.png';
    await writeFile(join(workspace, before), 'pre-existing workspace file');
    game = await serveGame(workspace, resolve(deps));
    const { origin } = game;
    const frames = [], unusable = [];
    mcp = await startMcp({ deps: resolve(deps), workspace, output, origin, signal,
      log(event, data) { if (event === 'unusable_result') unusable.push(data.ordinal); },
      retain(name, png, ordinal) { frames.push({ name, png, ordinal }); } });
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
      ['browser_take_screenshot', { filename: `../${before}` }], ['browser_take_screenshot', { filename: join(workspace, before) }],
      ['browser_take_screenshot', { filename: before, type: 'jpeg' }], ['browser_snapshot', { filename: 'other.txt' }],
    ]) assert.equal((await call(name, args)).error?.code, -32602, name);
    assert.equal(frames.length, 0);
    const ok = async (name, args) => {
      const { result } = await call(name, args);
      assert.ok(result && !result.isError, name);
    };
    await ok('browser_navigate', { url: `${origin}/` });
    const screenshot = { type: 'png', filename: before };
    await ok('browser_take_screenshot', screenshot);
    assert.equal(frames.length, 1, 'named PNG must be archived by the time the client receives the reply');
    await ok('browser_resize', { width: 640, height: 480 });
    await ok('browser_take_screenshot', screenshot);
    const captures = mcp.calls.filter(c => c.screenshot && c.success);
    assert.deepEqual(captures.map(c => c.screenshot), [before, before]);
    assert.ok(captures[0].ordinal < captures[1].ordinal);
    assert.deepEqual(frames.map(f => [f.name, f.ordinal]), captures.map(c => [before, c.ordinal]));
    assert.deepEqual(frames.map(f => [f.png.toString('hex', 0, 8), f.png.readUInt32BE(16)]),
      [['89504e470d0a1a0a', 1280], ['89504e470d0a1a0a', 640]]);
    assert.equal(await readFile(join(workspace, before), 'utf8'), 'pre-existing workspace file');
    assert.deepEqual(unusable, []);
    const error = await call('browser_take_screenshot', { ...screenshot, fullPage: true, target: 'e1' });
    assert.equal(error.result?.isError, true);
    assert.equal(mcp.calls.at(-1).success, false);
    assert.equal(frames.length, 2);

    // Fault the real file between Playwright's successful reply and the proxy's read.
    const replies = channel('http.client.response.finish');
    const filename = '02-built.png', decoy = join(workspace, filename);
    await writeFile(decoy, frames[0].png);
    for (const fault of ['missing', 'hard link', 'junction']) {
      let changed;
      const replace = ({ response }) => response.prependOnceListener('end', () => {
        const images = readdirSync(output, { recursive: true }).filter(path => basename(path) === filename);
        if (images.length !== 1) return;
        const file = join(output, images[0]);
        rmSync(file);
        if (fault === 'hard link') linkSync(decoy, file);
        if (fault === 'junction') {
          rmdirSync(dirname(file));
          symlinkSync(workspace, dirname(file), 'junction');
        }
        changed = file;
      });
      replies.subscribe(replace);
      try { await ok('browser_take_screenshot', { filename }); }
      finally { replies.unsubscribe(replace); }
      assert.ok(changed, fault);
      assert.equal(mcp.calls.at(-1).success, false, fault);
      assert.equal(unusable.at(-1), mcp.calls.at(-1).ordinal, fault);
      assert.equal(frames.length, 2, 'a workspace PNG is not a substitute for missing evidence');
      if (fault === 'hard link') await rm(changed);
    }
    await ok('browser_close', {});
  } finally {
    await Promise.all([mcp?.close(), game?.close()]);
    await rm(root, { recursive: true, force: true });
  }
});

test('MCP rejects shared, nested and linked output roots before launch', async t => {
  const root = await mkdtemp(join(tmpdir(), 'voxel-paths-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const workspace = join(root, 'work'), nested = join(workspace, 'nested'), alias = join(root, 'alias');
  await mkdir(nested, { recursive: true });
  const sibling = await mkdtemp(join(root, 'browser-'));
  await symlink(sibling, alias, 'junction');
  for (const output of [workspace, nested, root, alias]) {
    await assert.rejects(startMcp({ workspace, output }), /separate real directory/);
  }
});
