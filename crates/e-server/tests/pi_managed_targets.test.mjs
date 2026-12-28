import { companion } from './pi_companion_fixture.mjs';
import assert from 'node:assert/strict';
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
