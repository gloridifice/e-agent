import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, realpathSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';
const [harness, omp, frontend, mode] = process.argv.slice(2);
const continuity = ['continuation', 'missing', 'clone', 'busy', 'unclean'].includes(mode);
const fallback = ['missing', 'clone'].includes(mode);
const nativeTurns = mode === 'continuation' ? 3 : fallback ? 2 : 1;
assert(harness && omp, 'pass the omp_acp test executable and absolute omp binary');
const root = mkdtempSync(join(tmpdir(), 'omp-acp-'));
const agent = join(root, '.omp', 'agent');
const cwd = join(root, 'project');
mkdirSync(agent, { recursive: true });
mkdirSync(cwd);
console.log(root);
let historyStep = 0;
let failure;
const modelRequests = new Map();
function count(text, marker) {
  return text.split(marker).length - 1;
}
const server = createServer((req, res) => {
  respond(req, res).catch((error) => {
    failure ??= error;
    if (!res.headersSent) res.writeHead(400);
    res.end();
  });
});

function historyCalls({ messages, tools }, stage) {
  const call = (id, name, args) => {
    const qualified = 'mcp__e_agent_' + name;
    assert(tools.some((t) => t.function.name === qualified), 'missing direct tool ' + qualified);
    return { id: name.startsWith('e_history_') ? 'lookup_' + id : id, name: qualified, args };
  };
  const results = messages.slice(messages.findLastIndex((m) => m.role === 'assistant') + 1);
  const result = (id) => {
    const target = id === 'help' ? id : 'lookup_' + id;
    const reply = results.find((m) => m.role === 'tool' && m.tool_call_id === target);
    assert(reply, 'missing direct result for ' + id);
    assert.doesNotMatch(reply.content, /backgrounded|awaiting approval/i);
    return JSON.parse(reply.content);
  };
  if (stage === 'empty') {
    if (messages.at(-1).role === 'user') return [call('empty', 'e_history_search', {})];
    const records = result('empty').records;
    assert(records.some((record) => record.kind === 'assistant'));
    const tools = records.filter((record) => record.kind === 'tool_summary');
    assert.deepEqual(tools.slice(0, 3).map((r) => r.operation), ['edit', 'command', 'custom'],
      'only the write, eval and tool help should appear after the initial edits');
    return [];
  }
  if (stage === 'upgrade') {
    if (messages.at(-1).role === 'user')
      return [call('pending', 'e_history_search', { kind: 'user', keyword: 'omp-probe-hello', limit: 1 })];
    assert.equal(result('pending').records[0].kind, 'user');
    return [];
  }
  switch (historyStep++) {
    case 0:
      return [call('help', 'e_tool_help', { tools: [{ name: 'e_history_search' }, { name: 'e_history_read' }] })];
    case 1:
      assert.equal(result('help').results.length, 2);
      return [
        call('users', 'e_history_search', { kind: 'user', order: 'asc', limit: 20 }),
        call('answers', 'e_history_search', { kind: 'assistant', order: 'desc', limit: 10 }),
        call('tools', 'e_history_search', { kind: 'tool_summary', order: 'asc' }),
      ];
    case 2: {
      const [first] = result('users').records;
      assert.equal(first.kind, 'user');
      assert.equal(result('answers').records[0].kind, 'assistant');
      const summaries = result('tools').records;
      assert.deepEqual(summaries.map((r) => r.operation), ['edit', 'edit', 'custom']);
      const write = summaries.find((r) => r.operation === 'edit' && r.status === 'completed');
      return [
        call('read', 'e_history_read', { id: first.id }),
        call('output', 'e_history_read', { id: write.id, field: 'result' }),
      ];
    }
    case 3:
      assert.equal(result('read').message.text, 'omp-probe-hello');
      const output = result('output').result;
      assert.equal(output.status, 'available');
      assert.match(output.text, /allow\.txt/);
      return [];
    default:
      throw Error('unexpected follow-up during OMP history lookup');
  }
}

async function respond(req, res) {
  let body = '';
  for await (const chunk of req) body += chunk;
  if (!req.url.endsWith('/chat/completions')) {
    res.writeHead(404).end();
    return;
  }
  const request = JSON.parse(body);
  assert.equal(request.model, 'localtest');
  if (continuity) return continuationReply(request, res);
  const stage = ['cold', 'continued', 'held', 'revieweval', 'empty', 'after', 'stop', 'eval',
    'history', 'upgrade', 'side', 'allow', 'deny', 'hello'].find((name) => body.includes('omp-probe-' + name));
  if (!stage) {
    throw Error('unexpected inference outside a test prompt');
  }
  modelRequests.set(stage, (modelRequests.get(stage) ?? 0) + 1);
  const last = JSON.stringify(request.messages.at(-1));
  if (stage === 'cold') {
    assert.equal(request.messages.at(-1).role, 'user');
    assert(request.tools.some(({ function: { name } }) => name === 'mcp__e_agent_e_history_search'),
      'fresh OMP worker did not expose the current history bridge');
    const open = '<historical-reference>';
    const close = '</historical-reference>';
    let previous = -1;
    for (const marker of ['omp-probe-cold', open, 'omp-probe-stop', 'omp-probe-after', 'answer-after',
      'omp-probe-held', 'omp-probe-continued', 'answer-continued', close]) {
      assert.equal(count(body, marker), 1, `wrong number of cold occurrences of ${marker}`);
      const position = last.indexOf(marker);
      assert(position > previous, `cold ${marker} missing or out of order in the new input`);
      previous = position;
    }
    assert.deepEqual(request.messages.slice(0, -1).filter(({ role }) => role !== 'system'), [],
      'cold input contains resident native history');
    assert.doesNotMatch(body, /answer- side|native-eval-ok/, 'private history leaked into cold handoff');
  }
  let calls = [];
  const evaluate = stage === 'eval' || stage === 'revieweval';
  if (['history', 'upgrade', 'empty'].includes(stage)) {
    assert(body.includes('answer-allow') && !body.includes('answer- side'));
    calls = historyCalls(request, stage);
  } else if ((evaluate || ['deny', 'allow', 'after', 'held'].includes(stage)) && last.includes('omp-probe-' + stage)) {
    const args = evaluate
      ? { language: 'js', code: 'console.log("native-eval-ok")', title: 'Test eval' }
      : { path: stage + '.txt', content: 'verified-' + stage };
    calls = [{ id: 'call_' + stage, name: evaluate ? 'eval' : 'write', args }];
  }
  const tool = calls.length > 0;
  if (stage === 'eval' && !tool) assert(last.includes('native-eval-ok'), last);
  if (stage === 'revieweval' && !tool) {
    assert.equal(request.messages.at(-1).tool_call_id, 'call_revieweval');
    assert.doesNotMatch(last, /native-eval-ok/);
  }
  if (stage === 'after' || stage === 'continued') {
    const messages = request.messages;
    const contains = (m, role, text) => m.role === role && JSON.stringify(m.content).includes(text);
    const interrupted = messages.findIndex((m) => contains(m, 'user', 'omp-probe-stop'));
    assert(interrupted >= 0 && contains(messages[interrupted + 1], 'assistant', 'waiting'));
    assert(contains(messages[interrupted + 2], 'user', 'omp-probe-after'));
    assert.equal(messages.filter((m) => contains(m, 'user', 'omp-probe-stop')).length, 1);
    assert(messages.some((m) => contains(m, 'tool', 'native-eval-ok')));
    assert.equal(count(body, 'omp-probe-' + stage), 1, 'repeated live input');
    assert(!messages.slice(interrupted).some((m) => contains(m, 'user', '<historical-reference>')),
      'unexpected history handoff');
    assert(!body.includes('answer- side'));
  }
  console.log('model', stage, tool);
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  function event(delta, finish_reason = null) {
    const data = {
      id: 'chatcmpl-' + Date.now(),
      object: 'chat.completion.chunk',
      created: Math.floor(Date.now() / 1000),
      model: request.model,
      choices: [{ index: 0, delta, finish_reason }],
    };
    res.write('data: ' + JSON.stringify(data) + '\n\n');
  }
  event({ role: 'assistant' });
  if (tool) {
    event({
      tool_calls: calls.map(({ id, name, args }, index) => ({
        index, id, type: 'function', function: { name, arguments: JSON.stringify(args) },
      })),
    });
  } else if (stage === 'stop') {
    event({ content: 'waiting' });
    return;
  } else {
    event({ content: 'answer-' });
    if (stage === 'side') event({ content: ' ' });
    event({ content: stage });
  }
  event({}, tool ? 'tool_calls' : 'stop');
  res.end('data: [DONE]\n\n');
}
let nativeTurn = 0;
function continuationReply(request, res) {
  const turn = ++nativeTurn;
  assert(turn <= nativeTurns, 'unexpected inference');
  const dialogue = request.messages.filter(({ role }) => role === 'user' || role === 'assistant');
  const last = JSON.stringify(dialogue.at(-1));
  assert.match(last, new RegExp('omp-native-' + turn));
  if (fallback && turn === 2) {
    assert.equal(dialogue.length, 1);
    assert.match(last, /<historical-reference>.*omp-native-1.*native-answer-1.*<\/historical-reference>/);
    for (const marker of ['<historical-reference>', 'omp-native-1', 'native-answer-1', 'omp-native-2'])
      assert.equal(count(last, marker), 1);
  } else {
    assert.equal(dialogue.length, 2 * turn - 1);
    assert.doesNotMatch(last, /<historical-reference>|native-answer-/);
    if (turn > 1) assert.deepEqual(dialogue.at(-1).content, [{ type: 'text', text: 'omp-native-' + turn }]);
  }
  for (let i = 1; i <= turn && !(fallback && turn === 2); ++i) {
    const prompt = 'omp-native-' + i;
    assert.equal(count(JSON.stringify(request.messages), prompt), 1);
    assert.equal(dialogue[2 * (i - 1)].role, 'user');
    assert(JSON.stringify(dialogue[2 * (i - 1)]).includes(prompt));
    if (i < turn) {
      const answer = 'native-answer-' + i;
      assert.equal(count(JSON.stringify(request.messages), answer), 1);
      assert.equal(dialogue[2 * i - 1].role, 'assistant');
      assert(JSON.stringify(dialogue[2 * i - 1]).includes(answer));
      assert(!last.includes(prompt), 'new input contained an old prompt');
    }
  }
  assert(request.tools.some(({ function: { name } }) => name === 'mcp__e_agent_e_history_search'),
    'OMP worker did not expose the current history bridge');
  console.log('provider input', fallback && turn === 2 ? 'one fresh handoff' : 'new input only', 'omp-native-' + turn);
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  for (const [delta, finish_reason] of [[{ role: 'assistant' }, null],
    [{ content: 'native-answer-' }, null], [{ content: String(turn) }, null], [{}, 'stop']]) {
    res.write('data: ' + JSON.stringify({ id: 'omp-native-' + turn, object: 'chat.completion.chunk',
      created: 1, model: request.model, choices: [{ index: 0, delta, finish_reason }] }) + '\n\n');
  }
  res.end('data: [DONE]\n\n');
}

await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
writeFileSync(
  join(agent, 'models.yml'),
  JSON.stringify({
    providers: {
      probe: {
        baseUrl: 'http://127.0.0.1:' + server.address().port + '/v1',
        apiKey: 'dummy-key',
        api: 'openai-completions',
        models: ['default-test', 'localtest'].map((id) => ({
          id,
          name: id,
          contextWindow: 128000,
          maxTokens: 4096,
          input: ['text'],
          reasoning: false,
        })),
      },
    },
  }),
);
writeFileSync(
  join(agent, 'config.yml'),
  JSON.stringify({
    modelRoles: { default: 'probe/default-test' },
    enabledModels: ['probe/default-test', 'probe/localtest'],
    tools: { approvalMode: 'always-ask', commands: true },
  }),
);
const env = {
  HOME: root,
  USERPROFILE: root,
  PI_CODING_AGENT_DIR: agent,
  APPDATA: root,
  LOCALAPPDATA: root,
  CI: '1',
  PI_NO_TITLE: '1',
  PI_SKIP_VERSION_CHECK: '1',
};
for (const key of ['PATH', 'SystemDrive', 'SystemRoot', 'ComSpec', 'PATHEXT', 'TEMP', 'TMP', 'WINDIR'])
  env[key] = process.env[key];

mkdirSync(join(root, 'config'));
writeFileSync(
  join(root, 'config', 'config.toml'),
  "permissions.level = 'manual'\n[agents]\ndisabled = ['pi','codex','dsh','claude','cursor','antigravity']\n",
);
env.E_TEST_OMP_ROOT = root;
env.EAGENT_OMP_ACP_EXECUTABLE = realpathSync(omp);
if (frontend === 'desktop') env.E_TEST_OMP_DESKTOP = '1';
if (continuity) {
  env.E_TEST_OMP_CONTINUATION = mode;
  env.EAGENT_OMP_CONTINUATION_URL = 'http://127.0.0.1:' + server.address().port;
  env.EAGENT_OMP_CONTINUATION_DIR = join(root, 'managed-omp');
  mkdirSync(env.EAGENT_OMP_CONTINUATION_DIR);
}
try {
  const child = spawn(resolve(harness), ['--ignored', '--nocapture', '--exact',
    continuity ? 'omp_native_continuation' : 'omp_parent'], { cwd, env, stdio: 'inherit' });
  const [code] = await once(child, 'exit');
  if (failure) throw failure;
  assert.equal(code, 0);
  if (continuity) assert.equal(nativeTurn, nativeTurns);
  else {
    assert.equal(historyStep, 4, 'missing MCP history search/read result');
    for (const [stage, count] of [['stop', 1], ['after', 2], ['held', 1], ['continued', 1], ['cold', 1]])
      assert.equal(modelRequests.get(stage), count, `wrong number of ${stage} model requests`);
  }
  rmSync(root, { recursive: true, force: true, maxRetries: 3 });
} finally {
  server.closeAllConnections();
  server.close();
}
