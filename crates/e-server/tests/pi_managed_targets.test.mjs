import { companion } from './pi_companion_fixture.mjs';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';

test('Pi registers only the supplied declarations and restores them across reload', async t => {
  const parameters = {
    type: 'object', required: ['agent'], additionalProperties: false,
    properties: { agent: { type: 'string', enum: ['codex', 'pi'] } },
  };
  process.env.EAGENT_APP_BRIDGE_URL = 'http://127.0.0.1:12345/tasks';
  process.env.EAGENT_APP_BRIDGE_TOKEN = 'a'.repeat(64);
  process.env.EAGENT_APP_BRIDGE_SCOPE = 'shared-parent';
  process.env.EAGENT_APP_BRIDGE_TOOLS = JSON.stringify([
    { name: 'e_delegate', action: 'delegate', description: 'Fixture delegate', parameters },
  ]);
  for (const phase of ['launch', 'reload']) {
    const { registerManagedDelegation } = await companion(t, phase);
    const tools = [];
    assert.ok(registerManagedDelegation({ registerTool(tool) { tools.push(tool); }, registerCommand() {}, on() {} }));
    assert.deepEqual(tools.map(t => t.name), ['e_delegate']);
    assert.deepEqual(tools[0].parameters, parameters);
    assert.equal(tools[0].description, 'Fixture delegate');
    assert.equal(tools[0].exposure, 'direct');
    assert.equal(process.env.EAGENT_APP_BRIDGE_TOOLS, undefined);
    tools[0].parameters.properties.agent.enum.pop();
  }
});

test('Pi passes the native call and session identities for a closed delegation batch', async t => {
  let call;
  const server = createServer(async (req, res) => {
    const parts = [];
    for await (const part of req) parts.push(part);
    call = JSON.parse(Buffer.concat(parts));
    res.setHeader('content-type', 'application/json');
    res.end(JSON.stringify({ task_ids: ['first', 'second'] }));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => server.close());
  process.env.EAGENT_APP_BRIDGE_URL = `http://127.0.0.1:${server.address().port}/tasks`;
  process.env.EAGENT_APP_BRIDGE_TOKEN = 'a'.repeat(64);
  process.env.EAGENT_APP_BRIDGE_SCOPE = 'shared-parent';
  process.env.EAGENT_APP_BRIDGE_TOOLS = JSON.stringify([
    { name: 'e_delegate_batch', action: 'delegate_batch', description: 'Grouped delegation', parameters: {} },
  ]);
  const { registerManagedDelegation } = await companion(t);
  let tool;
  assert.ok(registerManagedDelegation({ registerTool(value) { tool = value; }, registerCommand() {}, on() {} }));
  const tasks = [{ agent: 'codex', prompt: 'first' }, { agent: 'pi', prompt: 'second' }];
  const result = await tool.execute('native-call', { tasks }, undefined, undefined, {
    sessionManager: { getSessionFile: () => 'owning-session' },
  });
  assert.deepEqual(call, { tasks, call_id: 'native-call', action: 'delegate_batch', session_id: 'owning-session' });
  assert.deepEqual(JSON.parse(result.content[0].text), { task_ids: ['first', 'second'] });
});
