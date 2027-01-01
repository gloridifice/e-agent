import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';

const model = 'gpt-5.5';

export function respond(res, text) {
  const id = `resp_${randomUUID()}`;
  const item = { id: `msg_${randomUUID()}`, type: 'message', role: 'assistant' };
  const output = { ...item, status: 'completed', content: [{ type: 'output_text', text }] };
  const events = [
    { type: 'response.created', response: { id, status: 'in_progress' } },
    { type: 'response.output_item.added', output_index: 0, item: { ...item, status: 'in_progress', content: [] } },
    { type: 'response.output_text.delta', item_id: item.id, output_index: 0, content_index: 0, delta: text },
    { type: 'response.output_item.done', output_index: 0, item: output },
    { type: 'response.completed', response: { id, status: 'completed', output: [output] } },
  ];
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  res.end(events.map(event => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(''));
}

export async function runCodex(ctx) {
  const turns = ['Name a river', 'Name a mountain'].map((prompt, index) => ({
    prompt, reply: `codex-${index + 1}-${randomUUID().slice(0, 8)}`,
  }));
  let received = 0;
  let compacted = false;
  let rejected = false;
  const server = createServer(async (req, res) => {
    if (req.method !== 'POST' || req.url !== '/v1/responses') {
      res.writeHead(404).end();
      return;
    }
    try {
      let body = '';
      for await (const chunk of req.setEncoding('utf8')) {
        body += chunk;
        if (body.length > 1024 * 1024) throw new Error('Oversized request');
      }
      const { input, model: requested, stream, tools } = JSON.parse(body);
      if (received === turns.length) {
        if (compacted || req.headers.authorization || requested !== model || stream !== true ||
            !turns.every(turn => JSON.stringify(input).includes(turn.prompt))) {
          throw new Error('Unexpected Codex compaction request');
        }
        compacted = true;
        return respond(res, 'Synthetic Codex compaction summary');
      }
      const exposed = JSON.stringify(tools);
      if (!exposed?.includes('e_history_search') || !exposed.includes('e_history_read')) {
        throw new Error('Shared history tools did not reach Codex inference');
      }
      const user = input.findLast(item => item.role === 'user');
      const turn = turns[received];
      if (req.headers.authorization || requested !== model || stream !== true || !turn ||
          !user.content.some(part => part.type === 'input_text' && part.text === turn.prompt)) {
        throw new Error('Unexpected request');
      }
      received++;
      respond(res, turn.reply);
    } catch {
      rejected = true;
      res.writeHead(400).end('Unexpected Codex acceptance request');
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

  const base = `http://127.0.0.1:${server.address().port}`;
  const home = join(ctx.home, '.codex');
  await mkdir(home);
  await writeFile(join(home, 'config.toml'), `
model = "${model}"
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
`);
  Object.assign(ctx.env, {
    CODEX_HOME: home,
    // The fixture rejects proxy traffic instead of forwarding it.
    HTTP_PROXY: base, HTTPS_PROXY: base, NO_PROXY: '127.0.0.1,localhost,::1',
  });
  await ctx.start('codex');
  for (const [index, turn] of turns.entries()) {
    await ctx.submit(turn.prompt);
    await ctx.expect(turn.reply, 30000);
    if (rejected || received !== index + 1) throw new Error('Unexpected Codex request sequence');
    await ctx.step(`Codex turn ${received}: ${model} request verified and loopback reply rendered`);
  }
  await ctx.submit('/compact');
  await ctx.expect('compacting complete', 30000);
  if (/Conversation history fallback|Restored (partial )?context/.test(ctx.screen())) throw new Error('Premature context recovery');
  if (rejected || !compacted || received !== turns.length) throw new Error('Codex did not finish the native control exactly once');
  await ctx.step('Codex completed native compaction without another inference or premature fallback');
}
