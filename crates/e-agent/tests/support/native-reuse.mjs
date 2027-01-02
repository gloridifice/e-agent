// Service-level installed CLI acceptance. The fixture supplies only model output;
// the service and installed CLIs decide and perform all binding and input work.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { isAbsolute, join, resolve } from 'node:path';
import { respond as codexReply } from '../../../../tools/acceptance/codex.mjs';

const [backend, harnessArgument, mode = 'reuse'] = process.argv.slice(2);
assert(['codex', 'dsh'].includes(backend), 'select codex or dsh');
assert(harnessArgument, 'pass the built codex_native or dsh_acp executable');
assert(['reuse', 'baseline', 'missing', 'truncated'].includes(mode), 'select reuse, baseline, missing or truncated');
assert(mode !== 'truncated' || backend === 'dsh', 'the truncated fixture is for DSH zstd history');
const negative = ['missing', 'truncated'].includes(mode);
const harness = realpathSync(resolve(harnessArgument));
const launchVar = backend === 'codex' ? 'E_TEST_CODEX_EXECUTABLE' : 'E_TEST_DSH_LAUNCHER';
const native = absoluteEnv(launchVar);
const pi = negative ? undefined : absoluteEnv('E_TEST_PI_EXECUTABLE');
if (process.platform !== 'win32') process.umask(0o077);
const root = realpathSync.native(mkdtempSync(join(tmpdir(), 'e-native-reuse-')));
const work = join(root, 'work');
const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
  /^(path|systemroot|windir|systemdrive|pathext|comspec|tmp|temp|programfiles(?:\(x86\))?|programw6432|programdata|psmodulepath)$/i.test(key)));
const providers = { codex: 'gpt-5.5', dsh: 'deepseek-v4-flash', pi: 'reuse-pi' };
const user = step => `NR_USER_${String(step).padStart(2, '0')}_MARKER`;
const reply = step => `NR_REPLY_${String(step).padStart(2, '0')}_MARKER`;
const markers = text => [...text.matchAll(/NR_(?:USER|REPLY)_\d\d_MARKER/g)].map(match => match[0]);
const messagesText = content => typeof content === 'string' ? content : content?.map(part => part.text ?? '').join('\n') ?? '';
const observed = [];
let failure;
let passed = false;

function absoluteEnv(key) {
  assert(isAbsolute(process.env[key] ?? ''), `set ${key} to an absolute path to the installed launcher`);
  return realpathSync(process.env[key]);
}

function sse(res, events) {
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  res.end(events.map(event => event === '[DONE]' ? 'data: [DONE]\n\n' :
    `${event.type ? `event: ${event.type}\n` : ''}data: ${JSON.stringify(event)}\n\n`).join(''));
}

function modelReply(res, kind, model, step) {
  if (kind === 'codex') return codexReply(res, reply(step));
  const id = `reuse-${step}`;
  if (kind === 'pi') {
    const chunk = (delta, finish_reason) => ({ id, object: 'chat.completion.chunk', created: 123, model,
      choices: [{ index: 0, delta, finish_reason }] });
    return sse(res, [chunk({ role: 'assistant', content: reply(step) }, null), chunk({}, 'stop'), '[DONE]']);
  }
  sse(res, [
    { type: 'message_start', message: { id, type: 'message', role: 'assistant', model, content: [],
      stop_reason: null, stop_sequence: null, usage: { input_tokens: 24, output_tokens: 0 } } },
    { type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } },
    { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: reply(step) } },
    { type: 'content_block_stop', index: 0 },
    { type: 'message_delta', delta: { stop_reason: 'end_turn', stop_sequence: null }, usage: { output_tokens: 8 } },
    { type: 'message_stop' },
  ]);
}

const server = createServer(async (req, res) => {
  const kind = ({ '/codex/v1/responses': 'codex', '/v1/messages': 'dsh', '/pi/v1/chat/completions': 'pi' })[req.url?.split('?')[0]];
  // The proxy never forwards any request to a remote origin.
  if (!kind) return res.writeHead(404).end();
  try {
    assert.equal(req.method, 'POST');
    const auth = req.headers.authorization;
    if (kind === 'codex') assert.equal(auth, undefined, 'unexpected Codex credentials');
    if (kind === 'dsh') {
      const key = req.headers['x-api-key'];
      assert(auth === undefined || auth === `Bearer ${env.DEEPSEEK_API_KEY}`, 'unexpected DSH bearer');
      assert(key === undefined || key === env.DEEPSEEK_API_KEY, 'unexpected DSH API key');
      assert(key || auth, 'DSH did not select the fixture API key');
    }
    if (kind === 'pi') assert.equal(auth, 'Bearer reuse-loopback-only', 'unexpected Pi credentials');
    let raw = '';
    for await (const part of req.setEncoding('utf8')) {
      raw += part;
      assert(raw.length <= 1024 * 1024, 'oversized fixture request');
    }
    const body = JSON.parse(raw);
    const items = kind === 'codex' ? body.input : body.messages;
    assert(Array.isArray(items), 'model request missing input messages');
    const current = messagesText(items.findLast(item => item.role === 'user')?.content);
    const step = Number(markers(current)[0]?.match(/^NR_USER_(\d\d)/)?.[1]);
    assert(Number.isInteger(step) && step >= 1 && step <= (negative ? 2 : mode === 'reuse' ? 8 : 6), 'no current user marker in actual model request');
    assert.equal(body.model, providers[kind]);
    assert.equal(body.stream, true);
    if (kind !== 'pi') {
      const tools = (body.tools ?? []).flatMap(tool => tool.type === 'namespace' ? tool.tools : [tool])
        .map(tool => tool.name ?? tool.function?.name);
      for (const suffix of ['e_history_search', 'e_history_read']) {
        assert(tools.some(name => name?.endsWith(suffix)), `${kind} did not expose ${suffix} to the model`);
      }
    }
    if (kind === 'dsh') {
      assert.equal(body.thinking?.type, 'enabled', 'DSH thinking was not enabled');
      assert.equal(body.output_config?.effort, 'low', 'DSH did not apply the explicit low effort');
    }
    const request = { kind, step, messages: items.map(item => ({ role: item.role, markers: markers(messagesText(item.content)) })).filter(item => item.markers.length) };
    observed.push(request);
    writeFileSync(join(root, 'model.json'), JSON.stringify(observed, null, 2));
    modelReply(res, kind, body.model, step);
  } catch (error) {
    failure ??= error;
    res.writeHead(400).end('unexpected local model request');
  }
});
server.on('connect', (_req, socket) => socket.destroy());

try {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const base = `http://127.0.0.1:${server.address().port}`;
  const home = join(root, 'home');
  const config = join(root, 'config');
  const codexHome = join(root, 'codex');
  const dshHome = join(root, 'dsh');
  const piHome = join(root, 'pi');
  for (const dir of [work, home, config, codexHome, dshHome, piHome, join(root, 'wire')]) mkdirSync(dir);
  Object.assign(env, {
    HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home,
    XDG_CONFIG_HOME: home, XDG_CACHE_HOME: home, XDG_DATA_HOME: home, XDG_STATE_HOME: home,
    EAGENT_CONFIG_DIR: config, GIT_CONFIG_NOSYSTEM: '1',
    CODEX_HOME: codexHome, DSH_HOME: dshHome, PI_CODING_AGENT_DIR: piHome, PI_OFFLINE: '1',
    HTTP_PROXY: base, HTTPS_PROXY: base, ALL_PROXY: base, NO_PROXY: '127.0.0.1,localhost,::1', NODE_USE_ENV_PROXY: '1',
    DEEPSEEK_BASE_URL: base, DEEPSEEK_API_KEY: 'sk-local-acp-probe', DSH_TELEMETRY_DISABLED: '1',
    E_TEST_REUSE_ROOT: root, E_TEST_REUSE_CASE: mode,
    E_TEST_REUSE_PROXY: backend, E_TEST_REUSE_NATIVE: backend === 'codex' ? native : process.execPath,
    [backend === 'codex' ? 'EAGENT_CODEX_EXECUTABLE' : 'EAGENT_DSH_ACP_EXECUTABLE']: harness,
  });
  if (backend === 'dsh') env.E_TEST_REUSE_DSH_SCRIPT = native;
  if (pi) env.EAGENT_PI_EXECUTABLE = pi;
  writeFileSync(join(config, 'config.toml'), 'project_memory = false\n[permissions]\nlevel = "full"\n');
  writeFileSync(join(codexHome, 'config.toml'), `
model = "gpt-5.5"
model_provider = "offline"
cli_auth_credentials_store = "file"
check_for_update_on_startup = false
openai_base_url = "${base}/codex/v1"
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
base_url = "${base}/codex/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
`);
  writeFileSync(join(piHome, 'models.json'), JSON.stringify({ providers: { acceptance: {
    baseUrl: `${base}/pi/v1`, api: 'openai-completions', apiKey: 'reuse-loopback-only',
    models: [{ id: providers.pi, name: 'Pi loopback', contextWindow: 32000, maxTokens: 2048 }],
  } } }));
  const version = spawnSync(env.E_TEST_REUSE_NATIVE, [...(backend === 'dsh' ? [native] : []), '--version'], {
    cwd: work, env, encoding: 'utf8', timeout: 10000,
  });
  assert.equal(version.status, 0, `${backend} version probe failed: ${version.error ?? version.stderr}`);
  assert.equal(version.stdout.trim(), backend === 'codex' ? 'codex-cli 0.178.0' : '0.2.2-rc.5', 'unexpected installed CLI profile');
  console.log(`${backend} ${version.stdout.trim()} ${mode} (synthetic loopback)`);
  const child = spawn(harness, ['native-reuse-drive'], { cwd: work, env, stdio: 'inherit' });
  const alarm = setTimeout(() => child.kill(), 310_000);
  try {
    const [code, signal] = await once(child, 'exit');
    if (failure) throw failure;
    assert.equal(code, 0, `service driver exited ${code ?? signal}`);
  } finally {
    clearTimeout(alarm);
  }
  verify();
  passed = true;
} finally {
  server.close();
  server.closeAllConnections();
  if (!passed || process.env.E_TEST_REUSE_KEEP === '1') console.error(`Synthetic loopback evidence: ${root}`);
  else rmSync(root, { recursive: true, force: true, maxRetries: 8, retryDelay: 100 });
}

function verify() {
  const wire = readdirSync(join(root, 'wire')).map(file => ({ file, entries:
    readFileSync(join(root, 'wire', file), 'utf8').trim().split('\n').filter(Boolean).map(line => JSON.parse(line)) }));
  const isCodex = backend === 'codex';
  const start = isCodex ? 'thread/start' : 'session/new';
  const resume = isCodex ? 'thread/resume' : 'session/resume';
  const send = isCodex ? 'turn/start' : 'session/prompt';
  const id = isCodex ? 'threadId' : 'sessionId';
  function readback(process, request) {
    const result = process.entries.find(([dir, frame]) => dir === 'recv' && frame.id === request.id && !frame.method)?.[1];
    assert(result && !result.error, `${request.method} did not receive a successful correlated response`);
    return result.result;
  }
  const bindRequests = process => process.entries.filter(([dir, frame]) => dir === 'send' && [start, resume].includes(frame.method)).map(([, frame]) => frame);
  const turns = wire.flatMap(process => process.entries.flatMap(([dir, frame]) => {
    if (dir !== 'send' || frame.method !== send) return [];
    const blocks = isCodex ? frame.params.input : frame.params.prompt;
    const input = blocks.map(part => part.text ?? '').join('\n');
    const first = markers(input)[0];
    const step = Number(first?.match(/^NR_USER_(\d\d)/)?.[1]);
    assert(Number.isInteger(step), 'outbound native input has no current user marker');
    return [{ process, frame, input, step }];
  })).sort((a, b) => a.step - b.step);
  assert.deepEqual(turns.map(turn => turn.step), negative ? [1, 2] : [1, 2, 3, 5, 6], 'missing, duplicated or unplanned native dispatch');
  assert.deepEqual(observed.map(request => [request.kind, request.step]), negative ? [[backend, 1], [backend, 2]] :
    [[backend, 1], [backend, 2], [backend, 3], ['pi', 4], [backend, 5], [backend, 6],
      ...(mode === 'reuse' ? [['pi', 7], ['pi', 8]] : [])], 'unexpected inference or a second delivery');
  if (negative) assert(wire.length >= 2 && wire.length <= 3, 'missing history must allow at most one cleanup and fresh retry');
  else assert.equal(wire.length, 4, 'unexpected native process activity, including a passive attach or redundant handoff');

  const original = turns[0].frame.params[id];
  assert(typeof original === 'string' && original.length > 0);
  const processes = new Set(turns.map(turn => turn.process));
  const credentials = new Set();
  const nativeIds = new Set();
  for (const process of processes) {
    const owned = turns.filter(turn => turn.process === process);
    const step = owned[0].step;
    const method = mode === 'reuse' && (step === 3 || step === 6) ? resume : start;
    const expectedId = step === 6 ? turns.find(turn => turn.step === 5).frame.params[id] : original;
    const bindings = bindRequests(process);
    assert.equal(bindings.length, 1, `turn ${step}: more than one native binding on the selected process`);
    const [binding] = bindings;
    assert.equal(binding.method, method, `turn ${step}: ${method === resume ? 'fresh reconstruction instead of verified native reuse' : 'expected fresh native context'}`);
    const bound = readback(process, binding);
    if (method === resume) {
      assert.equal(binding.params[id], expectedId, 'resume targeted the wrong saved identity');
      if (isCodex) {
        assert.equal(bound.thread.id, expectedId);
        assert.equal(bound.thread.historyMode, 'paginated');
        assert.equal(binding.params.excludeTurns, true);
        const resumeAt = process.entries.findIndex(([, frame]) => frame === binding);
        const firstSend = process.entries.findIndex(([, frame]) => frame === owned[0].frame);
        const summaries = entries => entries.filter(([dir, frame]) => dir === 'send' &&
          frame.method === 'thread/turns/list' && frame.params.threadId === expectedId && frame.params.itemsView === 'summary')
          .map(([, request]) => readback(process, request));
        const before = summaries(process.entries.slice(0, resumeAt)).at(-1);
        const after = summaries(process.entries.slice(resumeAt + 1, firstSend)).at(-1);
        assert(typeof bound.itemsRevision === 'string' && bound.itemsRevision.length, 'Codex resume did not attest an item revision');
        assert.equal(before?.itemsRevision, bound.itemsRevision, 'Codex did not verify the revision before resume');
        assert.equal(after?.itemsRevision, bound.itemsRevision, 'Codex did not recheck the revision before input');
      } else {
        assert(Array.isArray(bound.configOptions) && !bound.sessionId, 'expected the real config-only DSH resume reply');
        const list = process.entries.slice(0, process.entries.findIndex(([, frame]) => frame === binding))
          .filter(([dir, frame]) => dir === 'send' && frame.method === 'session/list');
        assert(list.some(([, request]) => readback(process, request).sessions?.some(row => row.sessionId === expectedId && samePath(row.cwd))),
          'DSH did not independently list the exact inactive session and workspace before resuming');
      }
    }
    const nativeId = isCodex ? bound.thread.id : method === start ? bound.sessionId : expectedId;
    assert(typeof nativeId === 'string' && nativeId.length);
    assert(owned.every(turn => turn.frame.params[id] === nativeId), 'native input did not target the selected session');
    if (method === start) assert(!nativeIds.has(nativeId), 'fresh native identity was already used');
    nativeIds.add(nativeId);
    if (isCodex) {
      assert(samePath(bound.thread.cwd), 'native Codex thread belongs to a different workspace');
    } else {
      assert(samePath(binding.params.cwd), 'DSH startup or resume targeted another workspace');
      for (const turn of owned) {
        const effort = process.entries.slice(0, process.entries.findIndex(([, frame]) => frame === turn.frame))
          .filter(([dir]) => dir === 'recv').reverse().flatMap(([, frame]) =>
            frame.result?.configOptions ?? frame.params?.update?.configOptions ?? [])
          .find(option => option.id === 'reasoning_effort' || option.category === 'thought_level');
        assert.equal(effort?.currentValue, 'low', `turn ${turn.step}: DSH did not confirm the selected effort before dispatch`);
      }
    }
    const mcp = isCodex ? binding.params.config?.['mcp_servers.e-agent'] : binding.params.mcpServers?.find(entry => entry.name === 'e-agent');
    const credential = isCodex ? mcp?.http_headers?.Authorization : mcp?.headers?.find(header => header.name === 'Authorization')?.value;
    assert(mcp?.url?.startsWith('http://127.0.0.1:'), 'binding did not receive a host MCP endpoint');
    assert(credential?.startsWith('Bearer ') && !credentials.has(credential), 'binding did not get renewed host MCP authority');
    credentials.add(credential);
  }
  assert.equal(processes.size, negative ? 2 : 4, 'the live reattach or cold boundary used the wrong number of native processes');
  if (!negative) assert.equal(turns[0].process, turns[1].process, 'live reconnect changed the native process');
  if (negative) {
    const unused = wire.filter(process => !processes.has(process));
    const abandoned = unused.flatMap(bindRequests);
    assert(abandoned.length <= 1 && abandoned.every(request => request.method === resume && request.params[id] === original),
      'fallback launched an unrelated binding or tried multiple candidates');
  }

  // Wire history is current prompt followed by an application reference. Native
  // retained history instead appears as earlier role-qualified provider messages.
  const exchange = step => [user(step), reply(step)];
  const history = step => Array.from({ length: step - 1 }, (_, index) => exchange(index + 1)).flat();
  const suffix = step => {
    if (step === 1 || (!negative && step === 2)) return [];
    return mode === 'reuse' && [3, 6, 8].includes(step) ? [] : history(step);
  };
  for (const { step, input } of turns) {
    assert.deepEqual(markers(input), [user(step), ...suffix(step)], `turn ${step}: duplicate, omitted or reordered wire input`);
    assert.equal(input.split('<historical-reference>').length - 1, Number(suffix(step).length > 0), `turn ${step}: missing or extra handoff wrapper`);
  }
  const resident = new Map();
  for (const request of observed) {
    const { step, kind } = request;
    const retain = (step === 2 && !negative) || (mode === 'reuse' && [3, 6, 8].includes(step));
    const current = { role: 'user', markers: [user(step), ...suffix(step)] };
    assert.deepEqual(request.messages, [...(retain ? resident.get(kind) ?? [] : []), current], `turn ${step}: actual model-visible records differ from native retained context plus the exact missing handoff`);
    resident.set(kind, [...request.messages, { role: 'assistant', markers: [reply(step)] }]);
  }
  console.log(`${backend} ${mode}: exact native method and identity, independent model context, and ordered transcript verified`);
}

function samePath(candidate) {
  if (typeof candidate !== 'string') return false;
  try { return realpathSync.native(candidate) === work; } catch { return false; }
}
