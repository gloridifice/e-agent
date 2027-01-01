import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, realpathSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';
const [harness, omp, frontend] = process.argv.slice(2);
assert(harness && omp, 'pass the omp_acp test executable and absolute omp binary');
const root = mkdtempSync(join(tmpdir(), 'omp-acp-'));
const agent = join(root, '.omp', 'agent');
const cwd = join(root, 'project');
mkdirSync(agent, { recursive: true });
mkdirSync(cwd);
console.log(root);
let historyResult = false;
let failure;
const server = createServer((req, res) => {
  respond(req, res).catch((error) => {
    failure ??= error;
    if (!res.headersSent) res.writeHead(400);
    res.end();
  });
});

async function respond(req, res) {
  let body = '';
  for await (const chunk of req) body += chunk;
  if (!req.url.endsWith('/chat/completions')) {
    res.writeHead(404).end();
    return;
  }
  const request = JSON.parse(body);
  assert.equal(request.model, 'localtest');
  const stage = ['after', 'stop', 'history', 'side', 'allow', 'deny', 'hello'].find((name) =>
    body.includes('omp-probe-' + name),
  );
  if (!stage) {
    throw Error('unexpected inference outside a test prompt');
  }
  const last = JSON.stringify(request.messages.at(-1));
  let tool = ['deny', 'allow', 'history'].includes(stage) && last.includes('omp-probe-' + stage);
  let mcp;
  if (stage === 'history') {
    assert(body.includes('answer-allow') && !body.includes('answer- side'));
    if (tool) mcp = ['e_tool_help', { tools: [{ name: 'e_history_search' }, { name: 'e_history_read' }] }];
    else if (last.includes('e_history_read') && last.includes('e_history_search'))
      mcp = ['e_history_search', { kind: 'user', keyword: 'omp-probe-hello', limit: 1 }];
    else if (last.includes('records')) {
      const id = last.replaceAll('\\', '').match(/"id"\s*:\s*"([^"]+)"/)?.[1];
      assert(id && /^[\w:.-]+$/.test(id));
      mcp = ['e_history_read', { id }];
    } else if (last.includes('omp-probe-hello') && last.includes('next_offset')) historyResult = true;
    tool = !!mcp;
  }
  if (stage === 'after') {
    assert(body.includes('answer-history'));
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
    const args = { path: stage + '.txt', content: 'verified-' + stage };
    if (stage === 'history') {
      const [name, args] = mcp;
      const command = 'mcp__e_agent_' + name + " -j '" + JSON.stringify(args) + "'";
      event({
        tool_calls: [
          {
            index: 0,
            id: 'call_' + name,
            type: 'function',
            function: { name: 'bash', arguments: JSON.stringify({ command }) },
          },
        ],
      });
    } else {
      event({
        tool_calls: [
          {
            index: 0,
            id: 'call_' + stage,
            type: 'function',
            function: { name: 'write', arguments: JSON.stringify(args) },
          },
        ],
      });
    }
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
    tools: { approvalMode: 'always-ask' },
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
try {
  const child = spawn(resolve(harness), ['--ignored', '--nocapture'], { cwd, env, stdio: 'inherit' });
  const [code] = await once(child, 'exit');
  if (failure) throw failure;
  assert.equal(code, 0);
  assert(historyResult, 'missing MCP history search/read result');
  rmSync(root, { recursive: true, force: true, maxRetries: 3 });
} finally {
  server.closeAllConnections();
  server.close();
}
