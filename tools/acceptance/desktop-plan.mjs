import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';

export const digest = (data) => createHash('sha256').update(JSON.stringify(data)).digest('hex');
export const adapters = ['pi', 'codex', 'antigravity', 'claude', 'cursor', 'dsh', 'omp'];
export const offline = {
  omp: { provider: 'acceptance', model: 'omp-test', effort: 'off', cost: 'loopback' },
  pi: { provider: 'acceptance', model: 'baseline', cost: 'loopback' },
  codex: { provider: 'offline', model: 'gpt-5.5', cost: 'loopback' },
  dsh: { provider: 'deepseek-official', model: 'deepseek-v4-flash', effort: 'low', cost: 'loopback' },
};
export const commands = {
  command: ['printf QA_COMMAND_OK', 15],
  nonzero: ['printf QA_COMMAND_ERROR; exit 7', 15],
  timeout: ['sleep 10', 1],
  stop: ['printf QA_COMMAND_STARTED; sleep 30', 40],
  pause: ['sleep 2; printf QA_COMMAND_HELD', 10],
};
export const commandResult = {
  command: 'QA_COMMAND_OK',
  nonzero: 'QA_COMMAND_ERROR',
  timeout: 'QA_TIMEOUT',
  stop: 'QA_CANCELLED',
  pause: 'QA_RESUMED',
};
export const childCases = ['delegate', 'cancel', 'parallel'];
const valid = (id) => typeof id === 'string' && /^[A-Za-z0-9._:/@+\[\]=,-]{1,256}$/.test(id);
const exact = (backend, model) => ({ backend, model });
const cap = (n, max) => Number.isSafeInteger(n) && n >= 0 && n <= max;

export function checkRoute(id, choice, row) {
  if (!row?.enabled || !row.installed) return row?.status ?? 'absent';
  if (!choice) return 'no approved selection';
  if (
    !['local-rate', 'subscription', 'user-approved'].includes(choice.cost) ||
    typeof choice.reason !== 'string' ||
    !choice.reason.trim() ||
    choice.reason.length > 180
  )
    return 'price or authorization unknown';
  if (choice.nativeDefault === true)
    return id === 'dsh' && ['native-default', 'ready'].includes(row.status) &&
      choice.cost === 'user-approved' &&
      !choice.model &&
      !choice.provider &&
      !choice.effort
      ? null
      : 'native default requires explicit approval';
  const { provider, model, effort } = choice;
  if (!valid(provider) || provider.includes('/') || !valid(model) || row.status !== 'ready')
    return 'no exact model';
  const hits = row.models.filter((m) => m.provider === provider && m.model === model);
  if (hits.length !== 1 || (effort != null && (!valid(effort) || !hits[0].efforts.includes(effort))))
    return 'unknown or ambiguous model/effort';
  return null;
}

export function plan({ mode, inventory, selection, suite = 'smoke', only = '', build }) {
  if (!['live', 'offline', 'fixture'].includes(mode) || !['smoke', 'full'].includes(suite))
    throw Error('Invalid mode or suite');
  const hosted = mode === 'live';
  if (
    hosted &&
    (!Array.isArray(selection?.allow ?? []) ||
      (selection.allow ?? []).some((name) => !['child', 'command', 'session'].includes(name)))
  )
    throw Error('Invalid authorization list');
  const choices = hosted ? selection.routes : mode === 'offline' ? offline : {};
  const limits = hosted ? selection.limits : { sends: 200, launches: 48, caseSeconds: 80, seconds: 1200 };
  if (
    !limits ||
    !cap(limits.sends, 500) ||
    !cap(limits.launches, 100) ||
    !cap(limits.seconds, 7200) ||
    !cap(limits.caseSeconds, 600) ||
    !limits.seconds ||
    !limits.caseSeconds
  )
    throw Error('Set finite sends, launches, seconds and caseSeconds limits');
  if (!choices || Object.keys(choices).some((id) => !adapters.includes(id))) throw Error('Unknown adapter');
  const routes = [],
    excluded = [],
    cases = [],
    blocked = [];
  for (const id of adapters) {
    const c = choices[id];
    const reason = hosted
      ? checkRoute(id, c, inventory.agents[id])
      : c
        ? null
        : 'no loopback peer';
    if (reason) {
      if (mode !== 'fixture') (c ? blocked : excluded).push({ id, reason });
      continue;
    }
    routes.push(
      exact(
        id,
        c.nativeDefault === true ? null : { provider: c.provider, model: c.model, reasoning_effort: c.effort ?? null },
      ),
    );
  }
  const filters = only ? only.split(',') : [];
  const matched = new Set();
  const full = suite === 'full';
  function add(kind, a, b, support = true, enabled = true) {
    const id = [kind, a?.backend, b?.backend].filter(Boolean).join('-');
    const hits = filters.filter((f) => f === kind || f === id);
    if (filters.length && !hits.length) return;
    for (const hit of hits) matched.add(hit);
    if (!support) {
      excluded.push({ id, status: 'unsupported', reason: 'unsupported by adapter or peer' });
      return;
    }
    if (!enabled && !hits.length) {
      excluded.push({ id, reason: 'outside smoke suite' });
      return;
    }
    if (hosted && id === 'history-omp') {
      (hits.length ? blocked : excluded).push({
        id,
        reason: 'Live OMP history requires manual approval. Use offline history-omp for Full access.',
      });
      return;
    }
    const launch =
      childCases.includes(kind) || kind === 'late'
        ? 'child'
        : Object.hasOwn(commands, kind)
          ? 'command'
          : kind === 'spawn'
            ? 'session'
            : null;
    if (hosted && launch && !selection.allow?.includes(launch)) {
      (hits.length ? blocked : excluded).push({ id, reason: `${launch} not authorized` });
      return;
    }
    const sends = !a
      ? []
      : kind === 'steering'
        ? [a, a, a]
        : kind === 'handoff' && full
          ? [a, b, a]
          : ['handoff', 'switch', 'spawn', 'reject', 'queued', 'late'].includes(kind)
            ? [a, b]
            : ['chat', 'history', 'interrupt', 'queue', 'pause', 'approval'].includes(kind)
              ? [a, a]
              : [a];
    const child = kind === 'late' ? a : b;
    // DSH accepts only native-default children. Never rewrite a live selection.
    const childRoute = mode === 'offline' && child?.backend === 'dsh' ? { backend: 'dsh', model: null } : child;
    const policy = {
      sends,
      children: launch === 'child' ? Array(kind === 'parallel' ? 2 : 1).fill(childRoute) : [],
      sessions: launch === 'session' ? [b] : [],
      commands: launch === 'command' ? [commands[kind]] : [],
    };
    cases.push({ id, kind, policy });
  }
  if (mode === 'fixture') {
    add('sidebar-agents');
    add('preview-privacy');
  }
  for (const [i, a] of routes.entries()) {
    const id = a.backend,
      pi = id === 'pi',
      shared = pi || id === 'codex';
    const managed =
      shared ||
      (hosted && id === 'antigravity' && choices[id].personalOAuth === true) ||
      id === 'dsh';
    add('chat', a);
    if (mode === 'offline' && pi) {
      add('guard', a, null, true, full);
      add('missing', a, null, true, full);
      add('withdraw', a, null, true, full);
      add('steering', a, null, true, full);
      add(
        'reject',
        a,
        routes.find((r) => r.backend === 'codex'),
        true,
        full,
      );
    }
    add('tools', a, null, hosted || pi || ['dsh', 'omp'].includes(id), full || pi || ['dsh', 'omp'].includes(id));
    if (!hosted && ['dsh', 'omp'].includes(id)) add('approval', a);
    add('alias', a, null, pi, full);
    add('history', a, null, id === 'omp' || (managed && (hosted || pi || id === 'dsh')), full);
    add('interrupt', a, null, true, full);
    add('queue', a, null, true, full);
    for (const kind of Object.keys(commands)) {
      if (kind === 'pause' && hosted) continue;
      add(kind, a, null, pi, full || kind === 'command');
    }
    for (const [j, b] of routes.entries()) {
      const ring = j === (i + 1) % routes.length;
      if (i !== j) {
        add('handoff', a, b, true, full || ring);
        if (!hosted) add('queued', a, b, true, full);
        if (!hosted && pi) add('late', a, b, true, full);
        if (i < j) add('switch', a, b, true, full || (i === 0 && j === 1));
      }
      const target = ['pi', 'codex', 'antigravity', 'dsh'].includes(b.backend);
      for (const kind of childCases)
        add(
          kind,
          a,
          b,
          managed && target && (hosted || pi || id === 'dsh'),
          kind === 'delegate' ? full || i === j : full && i === j,
        );
      add('spawn', a, b, managed && ['pi', 'codex'].includes(b.backend) && (hosted || pi || id === 'dsh'), full && i === j);
    }
  }
  if (filters.some((f) => !matched.has(f)) && !blocked.length) throw Error('Unknown or unavailable case filter');
  const sends = cases.reduce((n, c) => n + c.policy.sends.length, 0);
  const launches = cases.reduce(
    (n, { policy: p }) => n + p.children.length + p.sessions.length + p.commands.length,
    0,
  );
  if (sends > limits.sends || launches > limits.launches)
    blocked.push({ id: 'limits', reason: 'reduce scope or approve a larger budget' });
  if (!cases.length) blocked.push({ id: 'coverage', reason: 'no executable cases' });
  const data = {
    version: 1,
    mode,
    build,
    suite,
    only,
    inventory: hosted ? inventory : null,
    selection: hosted ? selection : null,
    limits,
    sends,
    launches,
    cases,
    blocked,
    excluded,
  };
  return { ...data, digest: digest(data) };
}

export function validate(saved, build, approval) {
  const rebuilt = plan({ ...saved, build });
  if (!isDeepStrictEqual(saved, rebuilt)) throw Error('Plan or binaries changed; plan again');
  if (saved.blocked.length) throw Error('Resolve blocked plan entries first');
  if (saved.mode === 'live' && approval !== saved.digest) throw Error('Live plan requires explicit --live DIGEST');
  if (saved.mode !== 'live' && approval !== undefined) throw Error('Cannot promote a non-hosted plan');
}
