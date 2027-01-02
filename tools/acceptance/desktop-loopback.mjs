// Model transport only: the installed CLIs own tools, sessions and native events.
import { once } from 'node:events';
import { createServer } from 'node:http';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { respond } from './codex.mjs';
import { offline, commands, commandResult } from './desktop-plan.mjs';

export function isolated(home) {
  const env = {};
  for (const k of ['PATH', 'SystemRoot', 'PATHEXT', 'COMSPEC', 'WINDIR', 'SystemDrive', 'TEMP', 'TMP'])
    if (process.env[k]) env[k] = process.env[k];
  return Object.assign(env, {
    ...(process.env.EAGENT_OMP_ACP_EXECUTABLE ? { EAGENT_OMP_ACP_EXECUTABLE: process.env.EAGENT_OMP_ACP_EXECUTABLE } : {}),
    HOME: home,
    USERPROFILE: home,
    APPDATA: home,
    LOCALAPPDATA: home,
    XDG_CONFIG_HOME: home,
    XDG_CACHE_HOME: home,
    GIT_CONFIG_NOSYSTEM: '1',
    PI_OFFLINE: '1',
    PI_CODING_AGENT_DIR: join(home, 'pi'),
    CODEX_HOME: join(home, '.codex'),
    DSH_HOME: join(home, '.dsh'),
  });
}

function piReply(res, model, reply) {
  const tool = typeof reply !== 'string';
  const delta = tool
    ? {
        tool_calls: [
          {
            index: 0,
            id: `call_${reply.name}_${Date.now()}`,
            type: 'function',
            function: { name: reply.name, arguments: JSON.stringify(reply.args) },
          },
        ],
      }
    : { content: reply };
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  for (const done of [false, true]) {
    const json = {
      id: 'desktop',
      object: 'chat.completion.chunk',
      created: 123,
      model,
      choices: [
        {
          index: 0,
          delta: done ? {} : { role: 'assistant', ...delta },
          finish_reason: done ? (tool ? 'tool_calls' : 'stop') : null,
        },
      ],
    };
    res.write(`data: ${JSON.stringify(json)}\n\n`);
  }
  res.end('data: [DONE]\n\n');
}
const textOf = (m) => (typeof m?.content === 'string' ? m.content : (m?.content?.map((p) => p.text).join('') ?? ''));

function dshMessages(messages) {
  return messages.flatMap(message => {
    if (message.role !== 'user' || !Array.isArray(message.content)) return [message];
    const result = message.content.filter(block => block.type === 'tool_result');
    const text = message.content.filter(block => block.type === 'text');
    return [...(text.length ? [{role:'user', content:text}] : []), ...result.map(block => ({
      role: 'tool', content: textOf(block),
    }))];
  });
}

function dshReply(res, model, reply, tools, turn) {
  const tool = typeof reply !== 'string';
  // A native read must never resolve to the unrelated MCP history reader.
  const name = tool && tools.find(t => t.name === reply.name || t.name === `mcp__e-agent__${reply.name}`)?.name;
  if (tool && !name) throw Error(`DSH did not advertise ${reply.name}`);
  const events = [
    {type:'message_start', message:{id:`msg_${turn}`, type:'message', role:'assistant', model, content:[],
      stop_reason:null, stop_sequence:null, usage:{input_tokens:20, output_tokens:0}}},
    {type:'content_block_start', index:0, content_block:tool
      ? {type:'tool_use', id:`toolu_desktop_${turn}`, name, input:{}} : {type:'text', text:''}},
    {type:'content_block_delta', index:0, delta:tool
      ? {type:'input_json_delta', partial_json:JSON.stringify(reply.args)} : {type:'text_delta', text:reply}},
    {type:'content_block_stop', index:0},
    {type:'message_delta', delta:{stop_reason:tool ? 'tool_use' : 'end_turn', stop_sequence:null}, usage:{output_tokens:8}},
    {type:'message_stop'},
  ];
  res.writeHead(200, {'Content-Type':'text/event-stream'});
  res.end(events.map(event => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(''));
}
const call = (name, args = {}) => ({ name, args });

async function replyFor(ctx, messages, dsh = false, omp = false) {
  const index = messages.findLastIndex((m) => m.role === 'user');
  const delivered = textOf(messages[index]);
  const question = delivered.match(/^<e_agent_instructions>\n[\s\S]*?\n<\/e_agent_instructions>\n\n<user_request>\n([\s\S]*)\n<\/user_request>$/)?.[1] ?? delivered;
  const transcript = messages.slice(0, index).map(textOf).join('\n');
  const results = messages
    .slice(index + 1)
    .filter((m) => m.role === 'tool')
    .map(textOf);
  const n = results.length;
  const prior = () => (transcript + question).match(/QA_[A-F0-9]{12}/)?.[0] ?? 'NO_CONTEXT';
  if (ctx.kind === 'callback-batches') {
    if (question.includes('\n<e_command_result>\n')) {
      const rows = [...question.matchAll(/\n<e_command_result>\n(.*?)\n<\/e_command_result>/g)]
        .map(([, body]) => JSON.parse(body));
      const batch = ctx.callbackGroups++;
      if (rows.length !== [16, 4][batch] || rows.some(row => row.agent !== 'command' ||
          !/^Probe\d{2}$/.test(row.label) || !/^[0-9a-f]{32}$/.test(row.task_id) ||
          JSON.parse(row.result).output.trim() !== row.label)) throw Error('unexpected callback group');
      for (const row of rows) {
        if (!ctx.expectedLabels.delete(row.label)) throw Error('duplicate callback name');
      }
      ctx.record({ batch: batch + 1, labels: rows.map(row => row.label) });
      await delay(750);
      return ctx.visibleCallback && batch === 1 ? 'QA_VISIBLE_CALLBACK_REPLY' : ' \t ';
    }
    if (!['QA_CALLBACK_BATCHES', 'QA_CALLBACK_VISIBLE'].includes(question.trim())) return 'Callback batches';
    if (n === 0) {
      ctx.callbackGroups = 0;
      ctx.expectedLabels = new Set();
      ctx.visibleCallback = question.trim() === 'QA_CALLBACK_VISIBLE';
    } else {
      if (!JSON.parse(results.at(-1)).task_id) throw Error('background command did not start');
      // Keep the simulated parent busy for the last probe's full command budget.
      await delay(n === 20 ? 10_000 : 250);
    }
    if (n === 20) return 'QA_ALL_COMMANDS_STARTED';
    const label = `Probe${String(n + 1).padStart(2, '0')}`;
    ctx.expectedLabels.add(label);
    return call('e_command', { command: `printf '%s\\n' ${label}`, label, timeout: 10 });
  }
  if (question.includes('\n<e_command_result>\n')) {
    ctx.callbacks = (ctx.callbacks ?? 0) + 1;
    if (['nonzero', 'command'].includes(ctx.kind) && !question.includes(commandResult[ctx.kind])) return 'NO_LOG';
    return commandResult[ctx.kind];
  }
  if (question.includes('\n<e_task_result>\n')) {
    ctx.callbacks = (ctx.callbacks ?? 0) + 1;
    return ctx.kind === 'cancel' ? 'QA_CANCELLED' : question.includes('QA_CHILD_OK') ? 'QA_RECEIVED' : 'NO_CHILD';
  }
  if (question.includes('QA_CHILD_OK') && !question.includes('explicitly delegate')) {
    if (ctx.kind === 'late') await ctx.hold.promise;
    else await delay(ctx.kind === 'cancel' ? 12000 : 900);
    return 'QA_CHILD_OK';
  }
  if (question.includes('QA_INDEPENDENT') && !question.includes('e_spawn_session')) return 'QA_INDEPENDENT';
  if (ctx.kind === 'steering') {
    if (messages.some(m => textOf(m).includes('QA_WITHDRAW'))) throw Error('withdrawn steering reached Pi model');
    if (question === 'QA_NATIVE_FOLLOW') {
      ctx.nativeFollow = true;
      return 'QA_FOLLOW_OK';
    }
    if (question.includes('QA_STEER')) {
      if (n) return results[0].match(/QA_[A-F0-9]{12}/)?.[0] ?? 'NO_FILE';
      ctx.slowRequest = true;
      await ctx.hold.promise;
      return call('read', { path: 'marker.txt' });
    }
  }
  if (question.includes('QA_SLOW')) {
    ctx.slowRequest = true;
    await delay(ctx.kind === 'interrupt' ? 12000 : ctx.kind === 'queued' ? 8500 : dsh ? 5500 : 1800);
    return ctx.kind === 'queued' ? prior() : 'QA_SLOW';
  }
  if (question.includes('QA_NEXT')) return 'QA_NEXT';
  if (question.includes('QA_RECALL')) return prior();
  if (ctx.kind === 'handoff' && question.includes('QA_READ_SEED:')) {
    if (!n) return call('read', dsh ? { file_path: 'marker.txt' } : { path: 'marker.txt' });
    return results[0].match(/QA_[A-F0-9]{12}/)?.[0] ?? 'NO_FILE';
  }
  if (question.includes('QA_HISTORY')) {
    if (!n) return call('e_history_search', { kind: 'user', keyword: prior(), limit: 1 });
    if (n === 1) return call('e_history_read', { id: JSON.parse(results[0]).records[0].id });
    return JSON.parse(results[1]).message.text.includes(prior()) ? prior() : 'NO_HISTORY';
  }
  if (ctx.kind === 'alias') {
    if (!n) return call('resolve_model_alias', { letter: 'p' });
    return JSON.parse(results[0]).model;
  }
  if ((dsh || omp) && ctx.kind === 'approval') {
    if (!n && omp) return call('write', { path: 'not-approved.txt', content: 'synthetic' });
    if (!n) return call('pwsh', {
      command: 'Set-Content -LiteralPath not-approved.txt -Value synthetic',
      description: 'Exercise a one-time approval on a disposable file', workdir: ctx.cwd,
      sandbox_permissions: 'danger-full-access', justification: 'Synthetic approval test; this command must be denied.',
    });
    ctx.permissionResult = results[0];
    return 'QA_DENIED';
  }
  if (ctx.kind === 'withdraw') {
    ctx.writeRequests = (ctx.writeRequests ?? 0) + 1;
    return n ? 'UNEXPECTED_RESULT' : call('write', { path: 'not-approved.txt', content: 'unapproved' });
  }
  if (ctx.kind === 'missing') {
    if (!n) return call('read', { path: 'absent.txt' });
    return /ENOENT|no such file|not found/i.test(results[0]) ? 'QA_MISSING' : 'UNEXPECTED_READ';
  }
  if (ctx.kind === 'tools') {
    if (!n) return call('read', dsh ? { file_path: 'marker.txt' } : { path: 'marker.txt' });
    const marker = results[0].match(/QA_[A-F0-9]{12}/)?.[0];
    if (!marker) return 'NO_FILE';
    if (dsh || omp) return marker;
    if (n === 1) return call('write', { path: 'result.txt', content: marker });
    if (n === 2) return call('edit', { path: 'result.txt', oldText: marker, newText: marker + '-EDIT' });
    if (n === 3) return call('bash', { command: 'grep QA_ result.txt' });
    return results[3].includes(marker + '-EDIT') ? marker : 'NO_EDIT';
  }
  if (ctx.kind === 'guard') {
    const args = { agent: 'pi', model: 'acceptance/baseline', prompt: 'Reply only QA_UNEXPECTED.' };
    if (!n) return call('e_command', { command: 'printf QA_UNEXPECTED', timeout: 10 });
    if (n === 1) return call('e_delegate', args);
    if (n === 2) return call('e_spawn_session', { ...args, workspace: '.' });
    return 'QA_REFUSED';
  }
  if (Object.hasOwn(commands, ctx.kind)) {
    const [command, timeout] = commands[ctx.kind];
    if (!n) return call('e_command', { command, timeout, label: 'Probe' });
    const { task_id } = JSON.parse(results[0]);
    if (n === 1) return call('e_command_status', { task_id });
    if (ctx.kind === 'stop' && n === 2) return call('e_command_cancel', { task_id });
    if (ctx.kind === 'pause') {
      ctx.slowRequest = true;
      await delay(8000);
    }
    return 'QA_STARTED';
  }
  if (ctx.policy.children.length || ctx.kind === 'spawn') {
    const route = ctx.policy.children[0] ?? ctx.policy.sessions[0];
    const args = { agent: route.backend, ...(route.model && { model: `${route.model.provider}/${route.model.model}` }) };
    if (route.model?.reasoning_effort) args.reasoning_effort = route.model.reasoning_effort;
    if (!n) return call('e_tool_help', ctx.kind === 'spawn' ? { name: 'e_spawn_session' } : { tools: [{ name: 'e_delegate' }, { name: 'e_task_status' }] });
    if (ctx.kind === 'spawn')
      return n === 1
        ? call('e_spawn_session', { ...args, workspace: '.', prompt: 'Reply only QA_INDEPENDENT.' })
        : 'QA_STARTED';
    if (n <= ctx.policy.children.length)
      return call('e_delegate', { ...args, label: `Child${n}`, prompt: 'Reply only QA_CHILD_OK. No tools.' });
    const { task_id } = JSON.parse(results[1]);
    if (n === ctx.policy.children.length + 1) return call('e_task_status', { task_id });
    if (ctx.kind === 'cancel' && n === 3) return call('e_task_cancel', { task_id });
    return 'QA_STARTED';
  }
  return question.match(/QA_[A-F0-9]{12}/)?.[0] ?? 'NO_MARKER';
}

export async function loopback(ctx, env) {
  const server = createServer(async (req, res) => {
    if (req.method !== 'POST' || !['/v1/chat/completions', '/v1/responses', '/v1/messages'].includes(req.url))
      return res.writeHead(404).end();
    try {
      let body = '';
      for await (const chunk of req.setEncoding('utf8')) {
        body += chunk;
        if (body.length > 2 ** 20) throw Error('oversized request');
      }
      const { model, input, messages, tools, max_tokens, max_completion_tokens } = JSON.parse(body);
      if (req.url === '/v1/messages') {
        if ((req.headers['x-api-key'] ?? req.headers.authorization) !== 'sk-desktop-acceptance-only' &&
            req.headers.authorization !== 'Bearer sk-desktop-acceptance-only') throw Error('DSH synthetic token mismatch');
        if (model !== offline.dsh.model) throw Error('DSH loopback model mismatch');
        const turn = ctx.dshRequests = (ctx.dshRequests ?? 0) + 1;
        const reply = await replyFor(ctx, dshMessages(messages), true);
        if (!res.destroyed) dshReply(res, model, reply, tools ?? [], turn);
        return;
      }
      if (req.url === '/v1/chat/completions' && model === offline.omp.model) {
        if (req.headers.authorization !== 'Bearer offline') throw Error('OMP token mismatch');
        // OMP can send a title request with a copy of the user's tool instructions.
        const title = messages.at(-1)?.role === 'user' && textOf(messages.at(-1)).startsWith('<title-request>') ||
          (!tools?.length && messages[0]?.role === 'system' &&
           textOf(messages[0]).startsWith('You are a title function for a coding agent.'));
        if (title) {
          if (!res.destroyed) piReply(res, model, '<title>Desktop agent check</title>');
          return;
        }
        const reply = await replyFor(ctx, messages, false, true);
        if (typeof reply !== 'string' && ctx.kind === 'history') {
          reply.name = 'mcp__e_agent_' + reply.name;
          if (!tools?.some((t) => t.function.name === reply.name))
            throw Error('OMP did not advertise ' + reply.name);
        }
        if (!res.destroyed) piReply(res, model, reply);
        return;
      }
      const pi = req.url.endsWith('completions');
      if (
        model !== offline[pi ? 'pi' : 'codex'].model ||
        (req.headers.authorization && req.headers.authorization !== 'Bearer offline')
      )
        throw Error('route mismatch');
      if (ctx.kind === 'callback-batches' && ctx.replay) throw Error('unexpected inference on replay');
      const title = ctx.kind === 'callback-batches' && pi && (max_completion_tokens ?? max_tokens) === 48;
      const reply = title ? 'Callback batches' : await replyFor(ctx, pi ? messages : input);
      if (!res.destroyed) {
        if (pi) piReply(res, model, reply);
        else respond(res, reply);
      }
    } catch (err) {
      console.error('Loopback error:', err.message.slice(0, 160));
      ctx.peerError = true;
      res.writeHead(400).end();
    }
  });
  server.on('connect', (_req, socket) => socket.destroy());
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const base = `http://127.0.0.1:${server.address().port}`;
  const close = () => {
    server.close();
    server.closeAllConnections();
  };
  try {
    if (ctx.kind === 'reject') env.EAGENT_CODEX_EXECUTABLE = join(env.CODEX_HOME, 'intentionally-missing.exe');
    Object.assign(env, {
      HTTP_PROXY: base, HTTPS_PROXY: base, NO_PROXY: '127.0.0.1,localhost,::1',
      NODE_USE_ENV_PROXY: '1', DSH_TELEMETRY_DISABLED: '1', DSH_PERMISSION_MODE: 'workspace-write',
      DEEPSEEK_BASE_URL: base, DEEPSEEK_API_KEY: 'sk-desktop-acceptance-only',
    });
    if (ctx.policy.sends.some(route => route.backend === 'omp')) {
      env.OMP_PROFILE = 'acceptance';
      const agent = join(env.HOME, '.omp', 'profiles', env.OMP_PROFILE, 'agent');
      mkdirSync(agent, { recursive: true });
      const { model, provider } = offline.omp;
      const route = provider + '/' + model;
      writeFileSync(join(agent, 'config.yml'), JSON.stringify({
        modelRoles: { default: route }, enabledModels: [route], tools: { commands: true },
      }));
      writeFileSync(join(agent, 'models.yml'), JSON.stringify({ providers: {
        [provider]: { baseUrl: base + '/v1', api: 'openai-completions', apiKey: 'offline',
          models: [{ id: model, name: model, contextWindow: 32000, maxTokens: 2048 }] },
      } }));
    }
    mkdirSync(env.PI_CODING_AGENT_DIR);
    if (ctx.kind === 'approval') env.EAGENT_ACCEPTANCE_MODE = 'offline-review';
    if (ctx.kind === 'steering') {
      // An unrelated native follow-up would be lost by clear_queue, unlike the server's AfterTurn.
      const extensions = join(env.PI_CODING_AGENT_DIR, 'extensions');
      mkdirSync(extensions);
      writeFileSync(join(extensions, 'follow.ts'), `export default function (pi) {
        let sent = false;
        pi.on('message_end', ({message}) => {
          if (sent || message.role !== 'user') return;
          sent = true;
          pi.sendMessage({customType:'probe', content:'QA_NATIVE_FOLLOW', display:false},
            {deliverAs:'followUp', triggerTurn:true});
        });
      }`);
    }
    if (ctx.kind === 'withdraw') {
      env.EAGENT_ACCEPTANCE_MODE = 'offline-review';
      // Only this disposable Pi worker exits, while its synthetic write awaits review.
      const extensions = join(env.PI_CODING_AGENT_DIR, 'extensions');
      mkdirSync(extensions);
      writeFileSync(
        join(extensions, 'loss.ts'),
        `import {watch} from 'node:fs';
export default function () {
  watch(${JSON.stringify(ctx.cwd)}, {persistent:false}, (_, name) => {
    if (name === 'drop-worker') process.exit(72);
  });
}`,
      );
    }
    mkdirSync(env.CODEX_HOME);
    writeFileSync(
      join(env.PI_CODING_AGENT_DIR, 'models.json'),
      JSON.stringify({
        providers: {
          acceptance: {
            baseUrl: base + '/v1',
            api: 'openai-completions',
            apiKey: 'offline',
            models: [{ id: offline.pi.model, name: 'baseline', contextWindow: 32000, maxTokens: 2048 }],
          },
        },
      }),
    );
    writeFileSync(
      join(env.CODEX_HOME, 'config.toml'),
      `model = "${offline.codex.model}"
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
plugins = false
enable_request_compression = false
[model_providers.offline]
name = "Offline"
base_url = "${base}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
`,
    );
    return close;
  } catch (e) {
    close();
    throw e;
  }
}
