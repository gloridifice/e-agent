import assert from 'node:assert/strict';
import { once } from 'node:events';
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import path from 'node:path';

export async function settings(ctx) {
  await ctx.start('pi');
  await ctx.submit('/help');
  await ctx.expect('Help — e');
  await ctx.expect('Global');
  if (!ctx.screen().includes('Reading View')) ctx.key('jjjj');
  await ctx.expect('Reading View');
  ctx.step('Open help and inspect keyboard actions');
  ctx.key('\x1b');
  await ctx.until(text => !text.includes('Help — e'), 'dismiss help');
  await ctx.submit('/settings');
  await ctx.expect('Appearance');
  ctx.key('\x1b[C');
  await ctx.expect('Language used by frontend');
  ctx.key('j'.repeat(10));
  await ctx.expect('Input history limit');
  assert(!/Retry model errors|additional retries/.test(ctx.screen()), 'Unsupported retry is still visible');
  ctx.step('Navigate to the final Behavior options without unsupported retry');
  ctx.key('\x1b');
  await ctx.until(text => !text.includes('Appearance'), 'dismiss settings');
}

// Model transport only. Input handling, RPC, commands and model selection belong to the installed Pi.
async function startPi(ctx) {
  const requests = [];
  const titles = [];
  const summaries = [];
  const expected = [];
  let snapshotPrefix;
  const server = http.createServer(async (req, res) => {
    try {
      assert.equal(req.url, '/v1/chat/completions');
      let body = '';
      for await (const chunk of req.setEncoding('utf8')) {
        body += chunk;
        assert(body.length <= 1024 * 1024, 'Oversized request');
      }
      const { messages, model, tools, max_tokens, max_completion_tokens } = JSON.parse(body);
      const last = messages.at(-1);
      const { content, role } = last;
      const text = typeof content === 'string' ? content : content.map(part => part.text).join('');
      const budget = max_completion_tokens ?? max_tokens;
      const title = budget === 48;
      const summary = /<conversation>/.test(text) && /summariz/i.test(messages[0].content);
      assert(!/Summarize the supplied conversation prefix/.test(messages[0].content), 'Text-only native compaction required a second inference');
      if (role === 'user' && !title && !summary) {
        const next = expected[requests.length];
        assert(next && next[0] === model && next[1] === text, 'Unexpected ordinary Pi request');
      }
      const lookup = role === 'user' && ['lookup the first turn', 'review saved tool result', 'record a tool snapshot'].includes(text);
      if (lookup || role === 'tool') {
        let name, args;
        if (lookup) {
          assert(tools.some(tool => tool.function.name === 'e_history_search'));
          assert(tools.some(tool => tool.function.name === 'e_history_read'));
          requests.push([model, text]);
          if (text === 'record a tool snapshot') {
            name = 'read';
            args = { path: 'snapshot-fixture.txt' };
          } else {
            name = 'e_history_search';
            args = text === 'lookup the first turn'
              ? { keyword: 'first turn', kind: 'user', order: 'asc', limit: 1 }
              : { keyword: 'snapshot-fixture.txt', kind: 'tool_summary', order: 'asc', limit: 1 };
          }
        } else if (last.tool_call_id === 'call_history_search') {
          const { records } = JSON.parse(text);
          assert.equal(records.length, 1);
          assert(!Object.hasOwn(records[0], 'text'));
          name = 'e_history_read';
          args = records[0].kind === 'user' ? { id: records[0].id } : { id: records[0].id, field: 'result', bytes: 4 };
        } else if (last.tool_call_id === 'call_read') {
          assert.match(text, /PI_LOCAL_SNAPSHOT_MARKER/);
        } else {
          assert.match(text, /^\{/, 'History read failed: ' + text.slice(0, 120));
          const data = JSON.parse(text);
          if (requests.at(-1)[1] === 'lookup the first turn') {
            assert.equal(data.message.text, 'first turn');
          } else if (last.tool_call_id === 'call_history_read_tail') {
            assert.equal(data.result.status, 'available');
            assert.equal(data.result.offset, 4);
            assert.equal(data.result.next_offset, null);
            assert.match(snapshotPrefix + data.result.text, /PI_LOCAL_SNAPSHOT_MARKER/);
          } else {
            assert.equal(last.tool_call_id, 'call_history_read');
            assert.equal(data.result.status, 'available');
            assert.equal(data.result.next_offset, 4);
            assert(data.result.grant);
            snapshotPrefix = data.result.text;
            name = 'e_history_read';
            args = { id: data.record.id, field: 'result', grant: data.result.grant, offset: data.result.next_offset };
          }
        }
        if (name) {
          const id = `call_${name.replace(/^e_/, '')}${args.grant ? '_tail' : ''}`;
          const tool_calls = [{ index: 0, id, type: 'function', function: { name, arguments: JSON.stringify(args) } }];
          res.writeHead(200, { 'content-type': 'text/event-stream' });
          for (const stop of [false, true]) {
            const delta = stop ? {} : { role: 'assistant', tool_calls };
            res.write(`data: ${JSON.stringify({ id: 'local', object: 'chat.completion.chunk', created: 123, model,
              choices: [{ index: 0, delta, finish_reason: stop ? 'tool_calls' : null }] })}\n\n`);
          }
          return res.end('data: [DONE]\n\n');
        }
      } else {
        assert.equal(role, 'user');
      }
      if (title) {
        assert.equal(messages.length, 2, 'Title request included history');
        assert.equal(messages[0].role, 'system');
        assert.match(messages[0].content, /conversation title/i);
        assert.equal(tools?.length ?? 0, 0, 'Title request exposed tools');
        titles.push([model, text]);
      } else if (summary) {
        assert.equal(messages.length, 2, 'Compaction included raw conversation messages');
        assert.equal(tools?.length ?? 0, 0, 'Compaction request exposed tools');
        if (summaries.length === 0) {
          assert.match(text, /Additional focus: conversation/);
          assert.match(text, /first turn/);
          assert.doesNotMatch(text, /retained before compaction/);
        } else {
          assert.match(text, /Earlier turns resolved model routing/);
          assert.match(text, /retained before compaction/);
          assert.doesNotMatch(text, /trigger automatic compaction/);
        }
        summaries.push(model);
      } else if (role !== 'tool') {
        requests.push([model, text]);
      }
      const automatic = !summary && text === 'trigger automatic compaction now';
      const answer = title ? 'Acceptance title' : summary ? 'Earlier turns resolved model routing and confirmed restored defaults.' : `Receipt-${requests.length}-${model}`;
      res.writeHead(200, { 'content-type': 'text/event-stream' });
      for (const stop of [false, true]) {
        const delta = stop ? {} : { role: 'assistant', content: answer };
        const event = { id: 'local', object: 'chat.completion.chunk', created: 123, model,
          choices: [{ index: 0, delta, finish_reason: stop ? 'stop' : null }],
          ...(stop ? { usage: { prompt_tokens: automatic ? 31000 : 100, completion_tokens: 6, total_tokens: automatic ? 31006 : 106 } } : {}) };
        res.write(`data: ${JSON.stringify(event)}\n\n`);
      }
      res.end('data: [DONE]\n\n');
    } catch (error) {
      requests.push(['invalid', error.message]);
      ctx.step(`Pi loopback rejected a request: ${error.message}`);
      res.writeHead(400).end();
    }
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  ctx.cleanup(async () => {
    const closed = once(server, 'close');
    server.close();
    server.closeAllConnections();
    await closed;
  });
  const dir = ctx.env.PI_CODING_AGENT_DIR;
  mkdirSync(path.join(dir, 'extensions'), { recursive: true });
  const provider = {
    baseUrl: `http://127.0.0.1:${server.address().port}/v1`, api: 'openai-completions', apiKey: 'offline',
    models: ['baseline', 'temporary'].map(id => ({ id, name: id, contextWindow: 32000, maxTokens: 2048 })),
  };
  writeFileSync(path.join(dir, 'models.json'), JSON.stringify({ providers: { acceptance: provider } }));
  writeFileSync(path.join(dir, 'settings.json'), JSON.stringify({ compaction: { enabled: true, keepRecentTokens: 8, reserveTokens: 2000 } }));
  writeFileSync(path.join(dir, 'extensions', 'local.js'), `
    import { writeFileSync } from 'node:fs';
    export default function (pi) {
      pi.registerCommand('acceptance-probe', {
        description: 'Confirm native command dispatch',
        handler: async args => { if (args === 'ok') writeFileSync('known-command', 'yes'); },
      });
      pi.on('input', async event => {
        if (event.text !== 'local only') return;
        writeFileSync('handled', 'yes');
        return { action: 'handled' };
      });
    }`);
  appendFileSync(path.join(ctx.env.EAGENT_CONFIG_DIR, 'config.toml'), `
startup_model = { agent = "pi", provider = "acceptance", model = "baseline" }
[[runtime_models]]
backend = "pi"
prompt_macros = [{ id = "alternate", model = "acceptance/temporary", prompt = "temporary turn" }]
`);
  writeFileSync(path.join(ctx.cwd, 'snapshot-fixture.txt'), 'PI_LOCAL_SNAPSHOT_MARKER\n');
  await ctx.start('pi');
  async function send(input, model = 'baseline', body = input) {
    expected.push([model, body]);
    await ctx.submit(input);
    const receipt = `Receipt-${expected.length}-${model}`;
    await ctx.until(text => {
      assert(!text.includes('Historical tool data (application permission)'), 'Unexpected history review in Full access');
      return text.includes(receipt);
    }, receipt);
    await ctx.until(() => titles.length > 0, 'isolated first-turn title request');
    assert.deepEqual(titles, [['baseline', 'first turn']]);
    assert.deepEqual(requests, expected);
    ctx.step(`Turn ${expected.length}: ${body} on ${model}`);
  }
  await send('first turn');
  return { send, requests, summaries };
}

export async function handled(ctx) {
  const { send } = await startPi(ctx);
  await ctx.submit('local only');
  await ctx.until(() => existsSync(path.join(ctx.cwd, 'handled')), 'Pi extension handled input');
  ctx.step('Pi handled a local input without inference');
  await send('after handled');
}

export async function command(ctx) {
  const { send, requests } = await startPi(ctx);
  await ctx.submit('/acceptance-probe ok');
  await ctx.until(() => existsSync(path.join(ctx.cwd, 'known-command')), 'registered Pi command');
  ctx.step('Registered extension command executed locally');
  await ctx.submit('/missing audit-only');
  await ctx.until(text => requests.length > 1 || text.includes('Unknown Pi command or skill'), 'unknown command error');
  assert.equal(requests.length, 1, 'Unknown command reached the model');
  await ctx.expect('❯ /missing audit-only');
  ctx.step('Reject an unknown slash command without inference and restore the draft');
  ctx.key('\x03');
  await ctx.until(text => !text.includes('❯ /missing'), 'clear rejected draft');
  await send('after rejection');
}

export async function route(ctx) {
  const { send, summaries } = await startPi(ctx);
  await send('retained before compaction');
  await ctx.submit('/compact conversation');
  await ctx.expect('compacting complete with baseline');
  assert.deepEqual(summaries, ['baseline']);
  ctx.step('Installed Pi completed manual compaction with custom instructions');
  await send('trigger automatic compaction now');
  await ctx.expect('auto compacting complete with default model');
  assert.deepEqual(summaries, ['baseline', 'baseline']);
  ctx.step('Installed Pi completed automatic compaction without a recovery notice');
  await send('alternate', 'temporary', 'temporary turn');
  assert.doesNotMatch(ctx.screen(), /Conversation checkpoint saved|Conversation history fallback|Restored (partial )?context/);
  await send('after override');
  await send('lookup the first turn');
  await send('record a tool snapshot');
  await send('review saved tool result');
  ctx.step('Full access returned both pages of a saved result through the installed Pi companion without a prompt');
}
