import assert from 'node:assert/strict';
import test from 'node:test';

for (const targets of [['codex', 'pi', 'antigravity'], ['codex', 'pi', 'antigravity', 'dsh']]) {
  test(`Pi registers the binding's targets across reload: ${targets}`, async () => {
    process.env.EAGENT_APP_BRIDGE_URL = 'http://127.0.0.1:12345/tasks';
    process.env.EAGENT_APP_BRIDGE_TOKEN = 'a'.repeat(64);
    process.env.EAGENT_APP_BRIDGE_SCOPE = 'ordinary-runs-only';
    process.env.EAGENT_APP_BRIDGE_TARGETS = JSON.stringify(targets);
    for (const phase of ['launch', 'reload']) {
      const { registerManagedDelegation } = await import(`../../adapters/e-adapter-pi/src/subagents.mjs?${targets.length}-${phase}`);
      const tools = new Map();
      assert.ok(registerManagedDelegation({
        registerTool(tool) { tools.set(tool.name, tool); },
        registerCommand() {},
        on() {},
      }));
      const schema = tools.get('e_delegate').parameters;
      assert.deepEqual(schema.properties.agent.enum, targets);
      assert.deepEqual(schema.properties.execution.enum, ['read_only', 'workspace_write']);
      assert.ok(!schema.required.includes('execution'));
      assert.equal(process.env.EAGENT_APP_BRIDGE_TARGETS, undefined);
    }
  });
}
