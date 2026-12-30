import assert from 'node:assert/strict';
import test from 'node:test';
import register from '../src/steering_companion.mjs';

test('checks never enqueue, expired messages are redacted even across runs', async () => {
  const hooks = {}, queue = [], statuses = [];
  let handle;
  register({
    on: (name, fn) => { hooks[name] = fn; },
    registerCommand: (_, command) => { handle = command.handler; },
    sendMessage: message => queue.push({ role: 'custom', ...message }),
  });
  const send = (id, fields) => handle(JSON.stringify({id, expires: Date.now() + 480000, ...fields}), {
    isIdle: () => false, ui: {setStatus: (_, value) => statuses.push(value)},
  });
  const a = 'e-steer-' + 'a'.repeat(32), b = 'e-steer-' + 'b'.repeat(32);
  hooks.agent_start();
  await send(a, {text:'same'});
  await send(a, {check:true});
  await send(a, {text:'same'});
  await send(a, {skip:true});
  await send(b, {text:'same'});
  await send(a, {skip:true});
  const old = hooks.message_end({message:queue[0]}).message;
  assert.deepEqual(old.content, []);
  assert.equal(hooks.message_end({message:queue[1]}), undefined);
  await send(b, {check:true});
  assert.equal(statuses.at(-1), `${b} consumed`);
  hooks.agent_settled();
  hooks.agent_start();
  for (const id of [a,b]) await send(id, {text:'same'});
  await send('e-steer-' + 'c'.repeat(32), {text:'expired before enqueue', expires: 1});
  assert.equal(queue.length, 2);
  assert.deepEqual(hooks.context({messages:[old,queue[1]]}).messages, [queue[1]]);
});
