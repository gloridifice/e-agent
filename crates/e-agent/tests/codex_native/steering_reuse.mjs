// node steering_reuse.mjs <codex_native test executable> <installed codex executable>
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { respond } from '../../../../tools/acceptance/codex.mjs';

const [harness, native] = process.argv.slice(2).map(path => {
  assert(isAbsolute(path), 'use absolute executable paths');
  return realpathSync(path);
});
assert(harness && native);
if (process.platform !== 'win32') process.umask(0o077);
const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'e-codex-steering-')));
const [home, config, codexHome, work, wire] = ['home', 'config', 'codex', 'work', 'wire'].map(dir => join(root, dir));
for (const dir of [home, config, codexHome, work, wire]) mkdirSync(dir);
const markers = text => text.match(/Q(?:USER_\d\d|ANSWER_\d\d|STEER_INPUT|INTERIM)/g) ?? [];
const user = id => `QUSER_${String(id).padStart(2, '0')}`;
const answer = id => `QANSWER_${String(id).padStart(2, '0')}`;
const steer = 'QSTEER_INPUT';
const earlier = count => Array.from({ length: count }, (_, index) => [user(index + 1), answer(index + 1)]).flat();
const logs = () => readdirSync(wire).map(file => readFileSync(join(wire, file), 'utf8').split('\n').filter(Boolean).flatMap(line => {
  try { return [JSON.parse(line)]; } catch { return []; } // The proxy may still be writing the last frame.
}));
const sent = (log, method) => log.filter(([direction, frame]) => direction === 'send' && frame.method === method).map(([, frame]) => frame);
const result = (log, request) => log.find(([direction, frame]) => direction === 'recv' && frame.id === request.id && frame.result)?.[1].result;
let requests = 0;
let failure;
let passed = false;
const server = createServer(async (req, res) => {
  try {
    assert.equal(req.method, 'POST');
    assert.equal(req.url, '/v1/responses');
    assert.equal(req.headers.authorization, undefined);
    let body = '';
    for await (const chunk of req.setEncoding('utf8')) {
      body += chunk;
      assert(body.length <= 1024 * 1024);
    }
    const { input, model, tools } = JSON.parse(body);
    assert.equal(model, 'gpt-5.5');
    assert(JSON.stringify(tools).includes('e_history_search'));
    const count = ++requests;
    const expected = count <= 9 ? [...earlier(count - 1), user(count)] : [...earlier(8), user(9), steer];
    if (count === 11) expected.push(answer(9), user(10));
    assert(count <= 11);
    assert.deepEqual(markers(JSON.stringify(input)), expected);
    if (count === 9) {
      writeFileSync(join(root, 'steer-ready'), '');
      const deadline = Date.now() + 6000;
      while (Date.now() < deadline) {
        const [log] = logs();
        const [steering] = sent(log, 'turn/steer');
        if (steering && result(log, steering)?.turnId) return respond(res, 'QINTERIM');
        await delay(10);
      }
      throw Error('Codex did not acknowledge steering in the live turn');
    }
    respond(res, answer(count > 9 ? count - 1 : count));
  } catch (error) {
    failure ??= error;
    res.writeHead(400).end('Unexpected synthetic request');
  }
});
server.on('connect', (_req, socket) => socket.destroy());
try {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const base = `http://127.0.0.1:${server.address().port}`;
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    /^(path|systemroot|windir|systemdrive|pathext|comspec|tmp|temp|programfiles(?:\(x86\))?|programw6432|programdata|psmodulepath)$/i.test(key)));
  Object.assign(env, {
    HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home,
    XDG_CONFIG_HOME: home, XDG_CACHE_HOME: home, XDG_DATA_HOME: home, XDG_STATE_HOME: home,
    EAGENT_CONFIG_DIR: config, CODEX_HOME: codexHome,
    HTTP_PROXY: base, HTTPS_PROXY: base, ALL_PROXY: base, NO_PROXY: '127.0.0.1,localhost,::1',
    E_TEST_CODEX_STEERING_ROOT: root, E_TEST_REUSE_ROOT: root, E_TEST_REUSE_PROXY: 'codex',
    E_TEST_REUSE_NATIVE: native, EAGENT_CODEX_EXECUTABLE: harness,
  });
  writeFileSync(join(config, 'config.toml'), 'project_memory = false\n[permissions]\nlevel = "full"\n');
  writeFileSync(join(codexHome, 'config.toml'), `
model = "gpt-5.5"
model_provider = "offline"
cli_auth_credentials_store = "file"
check_for_update_on_startup = false
openai_base_url = "${base}/v1"
chatgpt_base_url = "${base}"
[analytics]
enabled = false
[skills]
include_instructions = false
[features]
memories = false
plugins = false
enable_request_compression = false
[model_providers.offline]
name = "Offline"
base_url = "${base}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
`);
  const version = spawnSync(native, ['--version'], { cwd: work, env, encoding: 'utf8', timeout: 10000 });
  assert.equal(version.status, 0);
  assert.equal(version.stdout.trim(), 'codex-cli 0.178.0');
  const child = spawn(harness, ['shared-steering'], { cwd: work, env, stdio: 'inherit', timeout: 45000 });
  const [exit] = await once(child, 'exit');
  if (failure) throw failure;
  assert.equal(exit, 0);
  assert.equal(requests, 11);

  const records = logs();
  assert.equal(records.length, 2, 'expected one worker per service attachment');
  const first = records.find(log => sent(log, 'thread/start').length === 1);
  const second = records.find(log => sent(log, 'thread/resume').length === 1);
  assert(first && second && first !== second);
  assert.equal(sent(first, 'thread/resume').length, 0);
  assert.equal(sent(second, 'thread/start').length, 0);
  const [start] = sent(first, 'thread/start');
  const [resume] = sent(second, 'thread/resume');
  assert.equal(result(first, start).thread.id, resume.params.threadId);
  assert.equal(result(second, resume).thread.id, resume.params.threadId);
  const bridges = [start, resume].map(frame => frame.params.config['mcp_servers.e-agent']);
  assert.notEqual(bridges[0].http_headers.Authorization, bridges[1].http_headers.Authorization);
  assert.deepEqual(sent(first, 'turn/start').map(frame => frame.params.input.map(part => part.text)),
    Array.from({ length: 9 }, (_, i) => [user(i + 1)]));
  assert.deepEqual(sent(first, 'turn/steer').map(frame => frame.params.input.map(part => part.text)), [[steer]]);
  assert.deepEqual(sent(second, 'turn/start').map(frame => frame.params.input.map(part => part.text)), [[user(10)]]);
  assert.equal(sent(second, 'turn/steer').length, 0);
  const beforeInput = second.slice(0, second.findIndex(([direction, frame]) => direction === 'send' && frame.method === 'turn/start'));
  const pages = sent(beforeInput, 'thread/turns/list').filter(frame => frame.params.itemsView === 'summary');
  assert(pages.some(frame => typeof frame.params.cursor === 'string'));
  const rev = result(second, resume).itemsRevision;
  assert(typeof rev === 'string' && rev.length > 0);
  assert(pages.every(page => result(beforeInput, page)?.itemsRevision === rev));
  passed = true;
  console.log('Codex 0.178.0: paginated steered text survived restart once, with fresh MCP authority');
} catch (error) {
  console.error(`Synthetic fixture evidence: ${root}`);
  throw error;
} finally {
  server.closeAllConnections();
  server.close();
  if (passed) rmSync(root, { recursive: true, force: true, maxRetries: 6, retryDelay: 100 });
}
