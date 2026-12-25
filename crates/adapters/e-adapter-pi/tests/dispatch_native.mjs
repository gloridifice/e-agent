// Runs the installed Pi CLI in the same process, with a disposable model and profile.
import { once } from 'node:events';
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const [, , pkg, ...args] = process.argv;
const root = process.cwd();
const profile = join(root, 'profile');
for (const key of Object.keys(process.env)) {
  if (!['PATH', 'SYSTEMROOT', 'PATHEXT', 'COMSPEC', 'WINDIR', 'SYSTEMDRIVE', 'TEMP', 'TMP',
    'EAGENT_APP_BRIDGE_URL', 'EAGENT_APP_BRIDGE_TOKEN', 'EAGENT_APP_BRIDGE_TARGETS', 'EAGENT_APP_BRIDGE_SCOPE'].includes(key.toUpperCase())) delete process.env[key];
}
Object.assign(process.env, {
  PI_CODING_AGENT_DIR: profile, PI_OFFLINE: '1', GIT_CONFIG_NOSYSTEM: '1',
  HOME: root, USERPROFILE: root, APPDATA: root, LOCALAPPDATA: root, XDG_CONFIG_HOME: root, XDG_CACHE_HOME: root,
});
mkdirSync(profile, { recursive: true });
writeFileSync(join(profile, 'settings.json'), JSON.stringify({
  retry: { enabled: true, maxRetries: 1, baseDelayMs: 25, maxDelayMs: 50 },
  compaction: { enabled: existsSync('callback-autocompact'), reserveTokens: 4096, keepRecentTokens: 160 },
}));
mkdirSync(join(profile, 'skills', 'dispatch-fixture'), { recursive: true });
writeFileSync(join(profile, 'skills', 'dispatch-fixture', 'SKILL.md'), '---\nname: dispatch-fixture\ndescription: A local dispatch test skill\n---\n\nOWNED_SKILL_BODY\n');


const originalWrite = process.stdout.write.bind(process.stdout);
process.stdout.write = (chunk, ...rest) => {
  const value = chunk.toString();
  if (existsSync('force-retry')) appendFileSync('retry-frames.jsonl', value);
  if (value.includes('"statusKey":"__pie_shared_steer_v4"') && value.includes(' sending"')) {
    appendFileSync('steer-admission', value);
  }
  return originalWrite(chunk, ...rest);
};

function reply(res, tool) {
  const delta = tool ? { tool_calls: [{ index: 0, id: tool.id, type: 'function', function: {
    name: tool.name, arguments: JSON.stringify(tool.args),
  } }] } : { content: 'LOCAL_PI_REPLY' };
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  for (const done of [false, true]) {
    const chunk = { id: 'local', object: 'chat.completion.chunk', created: 1, model: 'baseline', choices: [{
      index: 0, delta: done ? {} : { role: 'assistant', ...delta }, finish_reason: done ? (tool ? 'tool_calls' : 'stop') : null,
    }] };
    if (done && existsSync('callback-seed')) chunk.usage = { prompt_tokens: 30_000, completion_tokens: 5, total_tokens: 30_005 };
    res.write(`data: ${JSON.stringify(chunk)}\n\n`);
  }
  res.end('data: [DONE]\n\n');
}

let count = 0;
const server = createServer(async (req, res) => {
  if (req.method !== 'POST') return res.writeHead(405).end();
  if (!['/mcp', '/v1/chat/completions'].includes(req.url)) return res.writeHead(404).end();
  let body = '';
  for await (const chunk of req.setEncoding('utf8')) {
    body += chunk;
    if (body.length > 2 ** 20) return res.writeHead(400).end();
  }
  const payload = JSON.parse(body);
  if (req.url === '/mcp') {
    if (payload.method === 'initialize') appendFileSync('mcp-connections', 'initialize\n');
    if (payload.id === undefined) return res.writeHead(202).end();
    const result = payload.method === 'initialize' ? {
      protocolVersion: payload.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: 'fixture', version: '1' },
    } : payload.method === 'tools/list' ? { tools: [] } : {};
    return res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({ jsonrpc: '2.0', id: payload.id, result }));
  }
  if (req.headers.authorization !== 'Bearer offline' || !['baseline', 'compactor'].includes(payload.model)) return res.writeHead(400).end();
  appendFileSync('model-requests.jsonl', JSON.stringify(payload.messages) + '\n');
  const first = ++count === 1;
  const user = payload.messages.findLast(m => m.role === 'user');
  const successor = existsSync('detached-command') && JSON.stringify(user?.content)?.includes('DETACHED_SUCCESSOR') &&
    !payload.messages.some(m => m.role === 'tool' && m.tool_call_id === 'successor-probe');
  const gate = first ? 'release-model' : successor ? 'release-successor-model' : undefined;
  if (gate) while (!existsSync(gate) && !res.destroyed) await delay(5);
  if (res.destroyed) return;
  if (first && existsSync('force-retry')) {
    res.writeHead(429, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: { message: 'Rate limit exceeded (loopback)', type: 'rate_limit_error', code: 'rate_limit_exceeded' } }));
  } else {
    const probe = id => ({ id, name: 'dispatch_probe', args: { scope: 'different-directory', operation: 'not_classified' } });
    let tool = first && !existsSync('no-initial-tool') ? probe('tool-probe') : undefined;
    if (existsSync('detached-command')) {
      if (first) tool = { id: 'command-fixture', name: 'e_command', args: { command: 'printf DETACHED_COMMAND_RAN', timeout: 5 } };
      else if (successor) tool = probe('successor-probe');
    }
    reply(res, tool);
  }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
writeFileSync(join(profile, 'mcp.json'), JSON.stringify({ mcpServers: {
  offline_probe: { url: 'http://127.0.0.1:1/mcp', enabled: false },
  ...(existsSync('live-mcp') ? { reconnect_probe: { url: `http://127.0.0.1:${server.address().port}/mcp` } } : {}),
} }));
writeFileSync(join(profile, 'models.json'), JSON.stringify({ providers: { 'dispatch-test': {
  baseUrl: `http://127.0.0.1:${server.address().port}/v1`, api: 'openai-completions', apiKey: 'offline',
  models: ['baseline', 'compactor'].map(id => ({ id, name: id, contextWindow: 32000, maxTokens: 2048 })),
} } }));
const tool = join(root, 'dispatch_probe.mjs');
writeFileSync(tool, `import { existsSync, writeFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
export default function(pi) {
  if (existsSync('detached-command')) pi.on('tool_execution_start', async event => {
    if (event.toolName === 'bash' && event.parentToolCallId === 'command-fixture') {
      while (!existsSync('release-nested-bash')) await delay(5);
    }
  });
  pi.registerTool({ name:'dispatch_probe', label:'Probe', description:'Record a local one-time tool call',
    parameters:{type:'object', properties:{scope:{type:'string'}, operation:{type:'string'}}, required:['scope','operation']},
    async execute(_id, args, signal, _update, ctx) {
      if (existsSync('extension-ui')) {
        if (!await ctx.ui.confirm('Independent extension confirmation', 'Not a tool approval', { signal })) throw Error('extension confirmation declined');
        const selected = await ctx.ui.select('Independent extension question', ['Alpha', 'Beta'], { signal });
        writeFileSync('extension-choice', selected ?? 'none');
        const input = await ctx.ui.input('Short extension answer', '', { signal });
        writeFileSync('extension-input', input ?? 'none');
        const editor = await ctx.ui.editor('Long extension answer', '');
        writeFileSync('extension-editor', editor ?? 'none');
      }
      writeFileSync('approved-tool.json', JSON.stringify(args));
      return {content:[{type:'text', text:'Approved local tool'}]};
    },
  });
}`);
const bin = JSON.parse(readFileSync(join(pkg, 'package.json'), 'utf8')).bin.pi;
const entry = join(pkg, bin);
process.argv = [process.execPath, entry, ...args, ...(args.includes('--no-extensions') ? [] : ['--extension', tool])];
await import(pathToFileURL(entry));
