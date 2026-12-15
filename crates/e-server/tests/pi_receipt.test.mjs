import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import test from 'node:test';

test('Pi returns the matching receipt after a long result follow-up', { timeout: 5000 }, async (t) => {
  const delivery = { task_id: 'a'.repeat(32), receipt: 'b'.repeat(32), agent: 'pi', result: 'done' };
  const sent = Promise.withResolvers();
  const received = Promise.withResolvers();
  let offered = false;
  const server = createServer(async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    const request = JSON.parse(body);
    if (request.action === 'receive' && !offered) {
      offered = true;
      res.end(JSON.stringify(delivery));
    } else if (request.action === 'receipt') {
      res.end('{}');
      received.resolve(request);
    }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.close(); server.closeAllConnections(); });
  process.env.EAGENT_APP_BRIDGE_URL = `http://127.0.0.1:${server.address().port}/tasks`;
  process.env.EAGENT_APP_BRIDGE_TOKEN = 'c'.repeat(64);
  process.env.EAGENT_APP_BRIDGE_TARGETS = '["pi"]';
  const { registerManagedDelegation } = await import('../src/backends/pi/subagents.mjs');
  const hooks = {};
  const ctx = { sessionManager: { getSessionFile: () => 'session' } };
  registerManagedDelegation({
    on(name, handler) { hooks[name] = handler; },
    registerTool() {}, registerCommand() {}, sendMessage: sent.resolve,
  });
  t.after(() => hooks.session_shutdown());
  t.mock.timers.enable({ apis: ['setTimeout'] });
  hooks.session_start({}, ctx);
  const message = await sent.promise;
  t.mock.timers.tick(60 * 60 * 1000);
  hooks.agent_end({ messages: [message] }, ctx);
  const receipt = await received.promise;
  assert.equal(receipt.task_id, delivery.task_id);
  assert.equal(receipt.receipt, delivery.receipt);
});
