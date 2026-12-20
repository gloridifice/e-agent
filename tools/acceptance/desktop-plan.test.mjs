import test from 'node:test';
import assert from 'node:assert/strict';
import { plan, validate } from './desktop-plan.mjs';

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
