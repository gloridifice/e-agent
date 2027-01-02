import test from 'node:test';
import assert from 'node:assert/strict';
import { plan, validate } from './desktop-plan.mjs';
import { assessModels } from './desktop-models.mjs';

function request() {
  const row = {
    enabled: true,
    installed: true,
    status: 'ready',
    models: [{ provider: 'lab', model: 'test/v1', efforts: ['low'] }],
  };
  const route = {
    provider: 'lab',
    model: 'test/v1',
    effort: 'low',
    cost: 'local-rate',
    reason: 'cheapest tool-capable route in local rate card',
  };
  return {
    mode: 'live',
    build: 'a',
    inventory: { agents: { pi: row, codex: structuredClone(row) } },
    selection: {
      routes: { pi: route, codex: { ...route } },
      allow: ['child'],
      limits: { sends: 5, launches: 1, seconds: 200, caseSeconds: 60 },
    },
    only: 'handoff-pi-codex,delegate-pi-codex',
  };
}

test('live approval is bound to the binaries, routes, budget and directed cases', () => {
  const args = request(),
    ok = plan(args);
  validate(ok, 'a', ok.digest);
  assert.throws(() => validate(ok, 'a'), /explicit/);
  assert.throws(() => validate(ok, 'b', ok.digest), /changed/);
  assert.throws(() => validate(plan({ ...args, only: 'handoff-codex-pi' }), 'a', ok.digest), /explicit/);
  const changed = structuredClone(ok);
  changed.cases[1].policy.children[0].model.model = 'expensive';
  assert.throws(() => validate(changed, 'a', ok.digest), /changed/);
  args.selection.limits.launches = 0;
  const over = plan(args);
  assert.throws(() => validate(over, 'a', over.digest), /blocked/);
});

test('no fallback to a native default, ambiguous or unpriced route', () => {
  for (const change of [
    (a) => delete a.selection.routes.pi.cost,
    (a) => a.inventory.agents.pi.models.push(a.inventory.agents.pi.models[0]),
    (a) => (a.inventory.agents.pi.enabled = false),
    (a) => (a.selection.routes.pi.effort = 'high'),
    (a) => (a.selection.routes.pi.model = 'test'),
  ]) {
    const args = request();
    change(args);
    assert.ok(plan({ ...args, only: '' }).blocked.some((c) => c.id === 'pi'));
  }
  const args = request();
  args.selection.routes.dsh = { nativeDefault: true, cost: 'subscription', reason: 'unknown' };
  args.inventory.agents.dsh = { enabled: true, installed: true, status: 'native-default' };
  assert.ok(plan(args).blocked.some((c) => c.id === 'dsh'));
  args.selection.routes.dsh.cost = 'user-approved';
  args.only = 'chat-dsh';
  const dsh = plan(args);
  assert.deepEqual(dsh.cases[0].policy.sends, [{ backend: 'dsh', model: null }, { backend: 'dsh', model: null }]);
  assert.throws(() => validate(dsh, 'a'), /explicit/);
  validate(dsh, 'a', dsh.digest);
  args.inventory.agents.dsh = args.inventory.agents.pi;
  args.selection.routes.dsh = args.selection.routes.pi;
  const exact = plan(args);
  assert.deepEqual(exact.cases[0].policy.sends[0], {
    backend: 'dsh', model: { provider: 'lab', model: 'test/v1', reasoning_effort: 'low' },
  });
  assert.throws(() => validate(exact, 'a', dsh.digest), /explicit/);
});

test('compatibility distinguishes missing picker models, native aliases and wrong effort from blocked startup', () => {
  const luna = { provider: 'cursor', model: 'gpt-6-luna', efforts: ['none', 'medium'] };
  const models = [luna, { provider: 'cursor', model: 'auto', efforts: [] }];
  const agent = { enabled: true, installed: true, status: 'ready', models, discovered: models };
  const inspect = (route, switched) => ({ models, switched, current: route ?? { provider: 'cursor', model: 'auto' } });
  const assess = (change, session = inspect) => assessModels({ ...agent, ...change }, '1.0.0', session);
  assert.equal(assess({}).status, 'PASS');
  assert.equal(assess({ models: [] }).status, 'FAIL');
  assert.equal(assess({ models: [luna] }).status, 'FAIL');
  assert.equal(assess({}, () => ({ models: [{ ...luna, model: 'gpt-6-luna-none' }] })).status, 'FAIL');
  assert.equal(assess({}, (r, switched) => r ? { switched, current: { ...r, reasoning_effort: 'medium' } } : inspect(null)).status, 'FAIL');
  assert.equal(assess({}, (r) => inspect(r, r)).failures[0].reason, 'switch not confirmed');
  assert.equal(assess({}, () => ({ error: 'workspace trust required' })).status, 'BLOCKED');
  assert.equal(assess({ status: 'failed', reason: 'Unsupported', models: [] }).status, 'FAIL');
  assert.equal(assess({ enabled: false }, () => assert.fail('started a disabled CLI')).status, 'SKIPPED');
});

test('mounted DSH providers must reach the picker and selected efforts must match the profile', () => {
  const primary = { provider: 'local', model: 'one', efforts: ['low', 'high'] };
  const other = { provider: 'local', model: 'two', efforts: [] };
  const plugin = { provider: 'mounted', model: 'three', efforts: [] };
  const agent = { enabled: true, installed: true, status: 'ready', models: [primary, other], discovered: [primary, other] };
  function run(hide, efforts = primary.efforts) {
    return assessModels(agent, '1.0.0', (route, switched) => {
      const models = [{ ...primary, efforts: route ? efforts : [] }, other, plugin];
      return { models, mountedPicker: hide ? models.slice(0, 2) : models, current: route ?? other, switched };
    });
  }
  assert.equal(run(false).status, 'PASS');
  assert.deepEqual(run(false).liveOnly, [plugin]);
  assert.equal(run(true).status, 'FAIL');
  assert.equal(run(false, ['low']).status, 'FAIL');
});

test('offline DSH matrix exercises routed sends, approval, managed launches and history', () => {
  const result = plan({ mode: 'offline', suite: 'full', build: 'a',
    only: 'handoff-pi-dsh,handoff-dsh-pi,approval-dsh,delegate-dsh-dsh,cancel-dsh-dsh,parallel-dsh-dsh,delegate-pi-dsh,history-dsh,spawn-dsh-pi,spawn-dsh-dsh' });
  validate(result, 'a');
  const cases = Object.fromEntries(result.cases.map(c => [c.id, c.policy]));
  assert.deepEqual(cases['handoff-pi-dsh'].sends.map(r => r.backend), ['pi', 'dsh', 'pi']);
  assert.deepEqual(cases['handoff-dsh-pi'].sends.map(r => r.backend), ['dsh', 'pi', 'dsh']);
  assert.equal(cases['approval-dsh'].sends.length, 2);
  const child = { backend: 'dsh', model: null };
  for (const kind of ['delegate', 'cancel', 'parallel']) {
    const policy = cases[`${kind}-dsh-dsh`];
    assert.deepEqual(policy.sends, [{ backend: 'dsh', model: {
      provider: 'deepseek-official', model: 'deepseek-v4-flash', reasoning_effort: 'low',
    } }]);
    assert.deepEqual(policy.children, kind === 'parallel' ? [child, child] : [child]);
  }
  assert.deepEqual(cases['delegate-pi-dsh'].children, [child]);
  assert.deepEqual(cases['history-dsh'].sends.map(r => r.backend), ['dsh', 'dsh']);
  assert.deepEqual(cases['spawn-dsh-pi'].sessions.map(r => r.backend), ['pi']);
  assert.ok(result.excluded.some(c => c.id === 'spawn-dsh-dsh' && c.status === 'unsupported'));
});

test('full matrix preserves direction and gates independent launches separately', () => {
  const args = request();
  const result = plan({ ...args, only: 'handoff,spawn', suite: 'full' });
  assert.deepEqual(
    result.cases.map((c) => c.policy.sends.map((r) => r.backend)),
    [
      ['pi', 'codex', 'pi'],
      ['codex', 'pi', 'codex'],
    ],
  );
  assert.ok(result.blocked.some((c) => c.id === 'spawn-pi-codex'));
  assert.ok(result.blocked.some((c) => c.id === 'limits'));
});

test('OMP is a selectable live and offline chat parent', () => {
  const args = request();
  args.inventory.agents.omp = args.inventory.agents.pi;
  args.selection.routes = { omp: args.selection.routes.pi };
  args.only = 'chat-omp';
  const live = plan(args);
  assert.equal(live.cases[0].id, 'chat-omp');
  assert.equal(live.sends, 2);
  assert.equal(live.launches, 0);
  const manual = plan({ ...args, only: 'history-omp' });
  assert.equal(manual.sends, 0);
  assert.ok(manual.blocked.some((c) => c.id === 'history-omp' && /manual approval/.test(c.reason)));
  const offline = plan({ mode: 'offline', build: 'a', suite: 'full', only: 'chat-omp,history-omp' });
  assert.deepEqual(offline.cases.map((c) => c.id), ['chat-omp', 'history-omp']);
  assert.equal(offline.cases[0].policy.sends[0].backend, 'omp');
});
