import { companion } from './pi_companion_fixture.mjs';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';

test('shared Pi observation tools forward exact targets and nested history cursors without launching work', { timeout: 5000 }, async t => {
  const requests = [];
  const server = createServer(async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    assert.equal(req.headers.authorization, `Bearer ${'c'.repeat(64)}`);
    requests.push(JSON.parse(body));
    res.end(JSON.stringify({ observed: true }));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.close(); server.closeAllConnections(); });
  process.env.EAGENT_APP_BRIDGE_URL = `http://127.0.0.1:${server.address().port}/tasks`;
  process.env.EAGENT_APP_BRIDGE_TOKEN = 'c'.repeat(64);
  process.env.EAGENT_APP_BRIDGE_SCOPE = 'shared-parent';
  const conversation_id = 'a'.repeat(32), record = 'b'.repeat(32), grant = 'd'.repeat(32);
  const calls = [
    ['e_session_list', { latest: true, limit: 1 }],
    ['e_session_list', { name: 'Release', all_workspaces: true, before: { activity_unix_ms: 42, id: conversation_id } }],
    ['e_session_status', { conversation_id }],
    ['e_session_watch', { conversation_id, purpose: 'review results' }],
    ['e_session_watches', {}],
    ['e_session_unwatch', { watch_id: record }],
    ['e_session_search', { conversation_id, search: { tool: 'Read', through: 4, after: 2 } }],
    ['e_session_read', { conversation_id, read: { id: record, field: 'result', grant, offset: 4 } }],
  ];
  const names = new Set(calls.map(([name]) => name));
  process.env.EAGENT_APP_BRIDGE_TOOLS = JSON.stringify([...names].map(name => ({ name, action: name.slice(2) })));
  const { registerManagedDelegation } = await companion(t, 'observation');
  const tools = new Map(), hooks = {};
  registerManagedDelegation({ registerTool(tool) { tools.set(tool.name, tool); }, registerCommand() {}, on(name, handler) { hooks[name] = handler; } });
  t.after(() => hooks.session_shutdown());
  const ctx = { sessionManager: { getSessionFile: () => 'native-parent' } };
  for (const [name, args] of calls) {
    const result = await tools.get(name).execute('tool-call', args, undefined, undefined, ctx);
    assert.deepEqual(JSON.parse(result.content[0].text), { observed: true });
    assert.deepEqual(requests.at(-1), { ...args, action: name.slice(2), session_id: 'native-parent' });
    assert.equal(requests.at(-1).call_id, undefined);
  }
});

test('ordinary Pi runners do not register cross-session observation', async t => {
  delete globalThis[Symbol.for('pie.app-task-bridge')];
  process.env.EAGENT_APP_BRIDGE_URL = 'http://127.0.0.1:12345/tasks';
  process.env.EAGENT_APP_BRIDGE_TOKEN = 'e'.repeat(64);
  process.env.EAGENT_APP_BRIDGE_SCOPE = 'runner';
  process.env.EAGENT_APP_BRIDGE_TOOLS = JSON.stringify([{ name: 'e_capabilities', action: 'capabilities' }]);
  const { registerManagedDelegation } = await companion(t, 'ordinary-observation');
  const tools = [], hooks = {};
  registerManagedDelegation({ registerTool(tool) { tools.push(tool.name); }, registerCommand() {}, on(name, handler) { hooks[name] = handler; } });
  assert.ok(!tools.some(name => name.startsWith('e_session_')));
  hooks.session_shutdown();
});
