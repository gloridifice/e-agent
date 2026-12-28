import { companion } from './pi_companion_fixture.mjs';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import test from 'node:test';

test('Pi returns before native Bash finishes and forwards cancellation and output', { timeout: 5000 }, async t => {
  const task_id = 'a'.repeat(32);
  const native = Promise.withResolvers();
  const watched = Promise.withResolvers();
  const reported = Promise.withResolvers();
  const requests = [];
  const server = createServer(async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    const call = JSON.parse(body);
    requests.push(call);
    if (call.action === 'command') res.end(JSON.stringify({ task_id, execute: true }));
    else if (call.action === 'command_watch') watched.resolve(res);
    else if (call.action === 'command_output') {
      res.end('{}');
      reported.resolve(call);
    } else res.writeHead(400).end('{}');
  });
  server.listen(0, '127.0.0.1');
  t.after(() => { server.closeAllConnections(); server.close(); });
  await once(server, 'listening');
  process.env.EAGENT_APP_BRIDGE_URL = `http://127.0.0.1:${server.address().port}/tasks`;
  process.env.EAGENT_APP_BRIDGE_TOKEN = 'b'.repeat(64);
  process.env.EAGENT_APP_BRIDGE_SCOPE = 'shared-parent';
  process.env.EAGENT_APP_BRIDGE_TOOLS = JSON.stringify([{name:'e_command', action:'command'}]);
  const { registerManagedDelegation } = await companion(t);
  const tools = new Map();
  registerManagedDelegation({ registerTool(tool) { tools.set(tool.name, tool); }, registerCommand() {}, on() {} });
  const ctx = {
    sessionManager: { getSessionFile: () => 'owner', getSessionId: () => 'owner' },
    tools: [{ name: 'bash' }],
    async executeTool(name, args, { signal }) {
      native.resolve({ name, args, signal });
      await once(signal, 'abort');
      return { isError: true, result: { content: [{ text: 'Cancelled by native Bash' }] } };
    },
  };
  const command = tools.get('e_command');
  await assert.rejects(command.execute('disabled', { command: 'echo x' }, null, null, { ...ctx, tools: [] }), /unavailable/);
  const answer = await command.execute('run', { command: 'echo x', cwd: "a'b" }, null, null, ctx);
  assert.equal(JSON.parse(answer.content[0].text).task_id, task_id);
  const { name, args, signal } = await native.promise;
  assert.equal(name, 'bash');
  assert.equal(args.command, "cd -- 'a'\\''b' || exit $?\necho x");
  assert.equal(signal.aborted, false);
  (await watched.promise).end('{"cancel":true}');
  const result = await reported.promise;
  assert.equal(signal.aborted, true);
  assert.equal(result.task_id, task_id);
  assert.equal(result.finished, true);
  assert.equal(result.exit_code, null);
  assert.equal(result.output, 'Cancelled by native Bash');
  assert.deepEqual(requests.map(r => r.action), ['command', 'command_watch', 'command_output']);
});
