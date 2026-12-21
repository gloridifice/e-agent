// Compare route identities, never display labels or the order of model menus.
const key = ({ provider, model }) => JSON.stringify([provider, model]);
const levels = (m) => [...m.efforts].sort();
const text = (s) => typeof s === 'string' && s.trim().length > 0;
const confirmed = (expected, actual) => actual && key(expected) === key(actual) &&
  (expected.reasoning_effort == null || expected.reasoning_effort === actual.reasoning_effort);

function index(rows, source, failures) {
  const result = new Map();
  for (const row of rows) {
    if (!text(row?.provider) || !text(row.model) || !Array.isArray(row.efforts) ||
        !row.efforts.every(text) || new Set(row.efforts).size !== row.efforts.length) {
      failures.push({ source, reason: 'invalid model or effort' });
      continue;
    }
    if (result.has(key(row))) failures.push({ source, reason: 'ambiguous identity', route: row });
    result.set(key(row), row);
  }
  return result;
}

function compare(picker, rows, source, failures) {
  const other = index(rows, source, failures);
  for (const [id, route] of other) {
    const shown = picker.get(id);
    if (!shown) failures.push({ source, reason: 'missing from picker', route });
    else if (JSON.stringify(levels(shown)) !== JSON.stringify(levels(route)))
      failures.push({ source, reason: 'effort mismatch', route, shown: shown.efforts });
  }
  for (const [id, route] of picker)
    if (!other.has(id)) failures.push({ source, reason: 'picker route not advertised', route });
}

// DSH mounts additional providers on session startup. Its reasoning option belongs
// to the selected model only; an absent option on another row is not an empty list.
function compareMounted(picker, native, report) {
  const live = index(native.mountedPicker, 'mounted picker', report.failures);
  compare(live, native.models, 'session', report.failures);
  const configured = new Set([...picker.values()].map((r) => r.provider));
  report.liveOnly = native.models.filter((r) => !configured.has(r.provider));
  report.effortsChecked = [];
  for (const route of picker.values()) {
    if (!live.has(key(route))) report.failures.push({ reason: 'configured route unavailable in session', route });
  }
  for (const route of live.values()) {
    if (configured.has(route.provider) && !picker.has(key(route)))
      report.failures.push({ reason: 'configured provider missing picker model', route });
  }
  compareSelectedEfforts(picker, native, report);
}

function compareSelectedEfforts(picker, native, report) {
  const id = key(native.current ?? {});
  const selected = native.models?.find((r) => key(r) === id);
  if (!selected) {
    report.blocked.push('no current model in session directory');
    return;
  }
  report.effortsChecked.push(selected);
  const shown = picker.get(id);
  if (shown && JSON.stringify(levels(selected)) !== JSON.stringify(levels(shown)))
    report.failures.push({ reason: 'selected effort options differ', route: selected, shown: shown.efforts });
}

export function assessModels(agent, version, inspect, reference = {}) {
  const failures = [], blocked = [], samples = [];
  const report = { version, discovery: agent.status, pickerCount: agent.models.length, failures, blocked, samples };
  if (!agent.enabled) return { ...report, status: 'SKIPPED', reason: 'disabled' };
  if (!agent.installed) return { ...report, status: 'BLOCKED', reason: 'missing CLI' };
  if (!reference || Object.keys(reference).some((k) => !['models', 'samples', 'version'].includes(k)) ||
      ('models' in reference && !Array.isArray(reference.models)) ||
      ('version' in reference && !text(reference.version))) throw Error('Invalid model reference');
  if (!version) blocked.push('CLI version unavailable');
  if (agent.status !== 'ready' || !agent.models.length)
    failures.push({ reason: 'no selectable models', detail: agent.reason ?? agent.status });
  const picker = index(agent.models, 'picker', failures);
  if (agent.discovered) compare(picker, agent.discovered, 'detached', failures);
  else blocked.push('no detached directory');
  // Optional independently recorded native identities catch omissions shared by both adapters.
  if (reference.models) compare(picker, reference.models, 'reference', failures);
  if (reference.version && reference.version !== version) blocked.push('reference version changed');
  const native = inspect(null);
  if (native.error) blocked.push(native.error);
  else {
    report.nativeCount = native.models.length;
    report.initial = native.current;
    if (!native.models.length) blocked.push('no native session directory');
    else if (native.mountedPicker) compareMounted(picker, native, report);
    else compare(picker, native.models, 'session', failures);
    if (picker.size === 1 && !reference.models) blocked.push('single model needs independent native reference');
  }
  if (!native.error && picker.size) {
    const alternative = [...picker.values()].find((r) => key(r) !== key(native.current ?? {}) && r.efforts.length)
      ?? [...picker.values()].find((r) => key(r) !== key(native.current ?? {})) ?? agent.models[0];
    const routes = reference.samples ?? [{ provider: alternative.provider, model: alternative.model,
      reasoning_effort: alternative.efforts.find((e) => e !== native.current?.reasoning_effort) ?? alternative.efforts[0] ?? null }];
    if (!Array.isArray(routes) || !routes.length || routes.length > 8 || routes.some((r) =>
      !text(r?.provider) || !text(r.model) || (r.reasoning_effort != null && !text(r.reasoning_effort)) ||
      Object.keys(r).some((k) => !['provider', 'model', 'reasoning_effort'].includes(k))))
      throw Error('Expected 1–8 exact samples with provider, model and optional reasoning_effort');
    for (const requested of routes) {
      const model = picker.get(key(requested));
      if (!model || (requested.reasoning_effort != null && !model.efforts.includes(requested.reasoning_effort))) {
        failures.push({ reason: 'sample unavailable in picker', requested });
        continue;
      }
      const switchTo = native.current && picker.has(key(native.current)) && !confirmed(requested, native.current)
        ? native.current : null;
      const sample = inspect(requested, switchTo);
      const { current, switched, error } = sample;
      if (!error && report.effortsChecked) compareSelectedEfforts(picker, sample, report);
      samples.push({ requested, confirmed: current, switchTo, switched, error });
      if (error) {
        if (['model switch rejected', 'adapter startup rejected'].includes(error))
          failures.push({ reason: error, requested, switchTo });
        else blocked.push(error);
        if (error === 'cleanup unconfirmed' || error === 'session helper failed or timed out') break;
      } else {
        if (!confirmed(requested, current)) failures.push({ reason: 'selection not confirmed', requested, current });
        if (switchTo && !confirmed(switchTo, switched)) failures.push({ reason: 'switch not confirmed', switchTo, switched });
      }
    }
  }
  return { ...report, status: failures.length ? 'FAIL' : blocked.length ? 'BLOCKED' : 'PASS' };
}
