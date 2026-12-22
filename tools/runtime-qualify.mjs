#!/usr/bin/env node
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { isolated } from './acceptance/desktop-loopback.mjs';
import { readRuntimeGraph } from './acceptance/runtime-graph.mjs';
import { artifact, json, matrix, sameBuild, scenarios, sha256, verify } from './acceptance/runtime-evidence.mjs';
import { terminate } from './acceptance/process.mjs';

const root = resolve(import.meta.dirname, '..');
const modes = ['architecture', 'fixtures', 'replay', 'native', 'rendered', 'performance'];
const preset = { offline: ['architecture', 'fixtures', 'replay', 'performance'], all: modes };
const terminalScript = 'tools/accept.mjs';
const desktopScript = 'tools/desktop-accept.mjs';
const stop = new AbortController();
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => stop.abort());
const { positionals: [mode = 'offline', ...inputs], values: opts } = parseArgs({ allowPositionals: true, options: {
  help: { type: 'boolean' }, out: { type: 'string' }, only: { type: 'string' }, timings: { type: 'boolean' },
  'dsh-launcher': { type: 'string' }, 'claude-executable': { type: 'string' }, review: { type: 'string' },
} });
const help = `node tools/runtime-qualify.mjs [offline|${modes.join('|')}|all]
  [--only CASE,...] [--out PARENT] [--timings]
  [--dsh-launcher PATH_TO_LIB_BIN_JS] [--claude-executable PATH]
node tools/runtime-qualify.mjs certify RUN_DIR [RUN_DIR ...] [--review DIR] [--out PARENT]
node tools/runtime-qualify.mjs list

Default offline: Cargo architecture, deterministic fixtures, scrubbed replay and workload checks.
Native and rendered modes opt in to trusted installed CLIs with isolated loopback inference only.
Rendered needs interactive Windows and FFmpeg. Add review.json to each printed Desktop run directory.
--timings also runs the release frame benchmark; elapsed times are not a pass threshold.
Cargo uses offline dependencies unless CARGO_NET_OFFLINE=false. Nothing installs or uses hosted inference.
A collection pass is not certification; certify requires clean matching revisions and complete evidence.`;

function git(...args) {
  return execFileSync('git', args, { cwd: root, encoding: 'utf8', timeout: 60_000, windowsHide: true }).trim();
}
const identity = () => ({ revision: git('rev-parse', 'HEAD'), dirty: !!git('status', '--porcelain', '--untracked-files=normal', '--ignore-submodules=none'),
  platform: process.platform, arch: process.arch, node: process.version });
const env = { ...Object.fromEntries(Object.entries(process.env).filter(([k]) =>
  !/^(EAGENT_|E_TEST_|DEEPSEEK_|DSH_|ANTHROPIC_|OPENAI_|CURSOR_|PI_CODING_AGENT_DIR|CODEX_HOME)/i.test(k))),
  CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE ?? 'true' };
const save = (dir, name, body) => writeFileSync(join(dir, name), `${JSON.stringify(body, null, 2)}\n`);
const unavailable = reason => ({ status: 'unavailable', reason });
const verdict = (status, reason) => ({ status: status === 'pass' ? 'pass' : status === 'blocked' ? 'unavailable' : 'fail', reason });
function newRun() {
  const parent = resolve(opts.out ?? tmpdir());
  mkdirSync(parent, { recursive: true });
  const dir = mkdtempSync(join(parent, 'runtime-qualify-'));
  console.log(`Evidence: ${dir}`);
  return dir;
}

async function invoke(dir, name, file, args, extraEnv = {}, ms = 1_200_000) {
  stop.signal.throwIfAborted();
  const log = `${name}.log`;
  const child = spawn(file, args, { cwd: root, env: { ...env, ...extraEnv }, windowsHide: true,
    detached: process.platform !== 'win32', stdio: ['ignore', 'pipe', 'pipe'] });
  const output = [];
  let size = 0;
  for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => {
    size += chunk.length;
    if (size <= (4 << 20)) output.push(chunk);
  });
  let status, error;
  try {
    [status] = await once(child, 'close', { signal: AbortSignal.any([stop.signal, AbortSignal.timeout(ms)]) });
  } catch (e) {
    error = e.code === 'ENOENT' ? 'missing executable' : 'interrupted, timed out, or failed to spawn';
  } finally {
    await terminate(child);
  }
  const text = Buffer.concat(output).toString('utf8');
  writeFileSync(join(dir, log), text || `${error ?? `exit ${status}`}\n`);
  if (size > (4 << 20)) error = 'diagnostic output exceeded its limit';
  return { status, log, text, error };
}

function version(dir, adapter, custom) {
  const home = mkdtempSync(join(dir, 'version-'));
  const args = custom && adapter === 'dsh' ? [process.execPath, [custom, '--version']]
    : custom ? [custom, ['--version']]
      : process.platform === 'win32' ? ['powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
        '$p = (Get-Command -Name $env:E_ACCEPT_CLI -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source; & $p --version; exit $LASTEXITCODE']]
        : [adapter, ['--version']];
  try {
    const output = execFileSync(...args, { cwd: home, env: { ...isolated(home), E_ACCEPT_CLI: adapter,
      DSH_TELEMETRY_DISABLED: '1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1' }, encoding: 'utf8',
      timeout: 25_000, maxBuffer: 8192, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
    return output.match(/\b\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?\b/)?.[0] ?? null;
  } catch { return null; }
}

function missing(result) {
  return result.error === 'missing executable' || /no matching package named|attempting to make an HTTP request, but --offline|ERR_MODULE_NOT_FOUND/.test(result.text);
}

function metrics(kind, text) {
  if (kind === 'projection') {
    const m = text.match(/scrollback-v1 resets=(\d+) materialized=(\d+) suffixes=(\d+)/);
    if (!m) throw Error('missing projection workload counters');
    return { resets: +m[1], materialized: +m[2], suffixes: +m[3] };
  }
  if (kind === 'frames') {
    const frames = [...text.matchAll(/^(\d+x\d+): (frames=\d+ .+)$/gm)].map(([, viewport, pairs]) =>
      ({ viewport, ...Object.fromEntries([...pairs.matchAll(/([a-z0-9_]+)=(\d+(?:\.\d+)?)/g)].map(([, k, v]) => [k, +v])) }));
    if (frames.length !== 3 || frames.some(m => !m.frames || !m.reading_moves || !m.bytes_p95 || !m.cells_p95 || !m.cached_lines || m.p95 < m.p50))
      throw Error('missing complete frame workload');
    return frames;
  }
}

async function cargo(dir, scenario, installedVersion) {
  const required = scenario.requires;
  const custom = required && opts[required];
  const args = [...scenario.cargo];
  if (required === 'claude-executable') args.push(custom);
  args.splice(1, 0, '--locked');
  const result = await invoke(dir, scenario.id, 'cargo', args, required === 'dsh-launcher' ? { E_TEST_DSH_LAUNCHER: custom } : {});
  const { status, log, text, error } = result;
  if (missing(result)) return { ...unavailable('Missing executable or offline dependency; see log'), log };
  if (status !== 0 || error) return { status: 'fail', reason: error ?? `Runner exited ${status}`, log };
  if (scenario.test && !text.split('\n').some(line => /^test \S*\b\S+ \.\.\. ok\s*$/.test(line) &&
      line.includes(scenario.test))) return { status: 'fail', reason: 'Expected Rust test was not exercised', log };
  const data = metrics(scenario.metric, text);
  const evidence = `${scenario.id}-execution.json`;
  save(dir, evidence, { case: scenario.id, kind: scenario.mode, status, log, args: args.map(arg => arg === custom ? '<explicit local launcher>' : arg),
    logSha256: sha256(readFileSync(join(dir, log))), metrics: data });
  return { status: 'pass', evidence, log, metrics: data, version: installedVersion ?? scenario.captureVersion };
}

async function terminal(dir, selected, versions) {
  const result = await invoke(dir, 'terminal', process.execPath, [terminalScript, '--out', dir, '--only', selected.map(s => s.terminal).join(',')]);
  const runs = readdirSync(dir).filter(name => name.startsWith('e-accept-'));
  return new Map(selected.map(s => {
    const evidence = runs.length === 1 ? `${runs[0]}/summary.json` : null;
    let summary;
    try { summary = json(dir, evidence); } catch { /* no usable runner summary */ }
    const row = summary?.results.find(r => r.name === s.terminal);
    return [s.id, { ...((missing(result) || !row || row.name !== s.terminal || row.kind !== 'native-pty-loopback')
      ? unavailable('No native PTY outcome; see terminal.log') : verdict(row.status)), evidence, version: versions.get(s.adapter), log: result.log }];
  }));
}

async function desktop(dir, selected, versions) {
  const rows = new Map();
  if (!selected.length) return rows;
  if (process.platform !== 'win32') return new Map(selected.map(s => [s.id, unavailable('Interactive Windows with DirectX is required')]));
  const build = await invoke(dir, 'desktop-build', process.execPath, [desktopScript, 'build']);
  if (build.status !== 0 || build.error) return new Map(selected.map(s => [s.id, {
    ...unavailable('Desktop acceptance build unavailable; see desktop-build.log'), log: build.log,
  }]));
  for (const mode of ['fixture', 'offline']) {
    const group = selected.filter(s => s.desktopMode === mode);
    if (!group.length) continue;
    const parent = join(dir, `desktop-${mode}`);
    const plan = await invoke(dir, `desktop-${mode}-plan`, process.execPath, [desktopScript, 'plan', '--out', parent,
      '--mode', mode, '--suite', 'full', '--only', group.map(s => s.desktop).join(',')]);
    const run = plan.status === 0 && await invoke(dir, `desktop-${mode}`, process.execPath,
      [desktopScript, 'run', '--plan', join(parent, 'plan.json'), '--out', parent], {}, 1_260_000);
    const runs = existsSync(parent) ? readdirSync(parent).filter(name => name.startsWith('desktop-qa-')) : [];
    const evidence = runs.length === 1 ? `desktop-${mode}/${runs[0]}/summary.json` : null;
    let summary;
    try { summary = json(dir, evidence); } catch { /* no usable runner summary */ }
    if (evidence) console.log(`Desktop review: ${join(dir, dirname(evidence))}`);
    for (const s of group) {
      const row = summary?.mode === mode && summary.results.find(r => r.id === s.desktop);
      rows.set(s.id, { ...(row ? verdict(row.status) : unavailable('No Desktop runner outcome')), evidence,
        log: run?.log ?? plan.log, version: versions.get(s.adapter), visual: row?.status === 'pass' ? 'pending' : 'unavailable' });
    }
  }
  return rows;
}

function observation(s, row, info) {
  return s.contracts.map(contract => ({ ...row, scope: 'scenario', case: s.id, description: s.description, contract, adapter: s.adapter,
    frontend: s.frontend ?? 'service', mode: s.mode, profile: s.desktopMode === 'fixture' ? 'synthetic-ui' :
      s.mode === 'native' || s.desktopMode === 'offline' ? 'isolated-loopback' : null,
    revision: info.revision, platform: info.platform, arch: info.arch }));
}

async function collect() {
  const selectedModes = preset[mode] ?? [mode];
  const only = opts.only?.split(',');
  if (only && (new Set(only).size !== only.length || only.some(id => !scenarios.some(s => s.id === id && selectedModes.includes(s.mode)))))
    throw Error('Expected distinct case IDs for the selected mode; run list');
  const selected = scenarios.filter(s => selectedModes.includes(s.mode) && (!only || only.includes(s.id)) &&
    (!s.timings || opts.timings || only?.includes(s.id)));
  const info = { schema: 1, ...identity(), mode };
  const dir = newRun();
  const outcomes = new Map();
  const versions = new Map();
  const versionFor = s => {
    const key = s.requires ?? s.adapter;
    if (!versions.has(key)) versions.set(key, version(dir, s.adapter, opts[s.requires]));
    return versions.get(key);
  };
  const pty = [], gui = [];
  for (const s of selected) {
    try {
      if (stop.signal.aborted) outcomes.set(s.id, unavailable('Interrupted'));
      else if (s.id === 'architecture') {
        const graph = readRuntimeGraph(root);
        save(dir, 'graph.json', graph);
        outcomes.set(s.id, { status: graph.ok ? 'pass' : 'fail', evidence: 'graph.json', reason: graph.issues.join('; ') || undefined });
      } else if (s.unavailable) outcomes.set(s.id, unavailable(s.description));
      else if (s.requires && (!opts[s.requires] || !existsSync(opts[s.requires]))) outcomes.set(s.id, unavailable(`Provide --${s.requires}`));
      else if (s.desktop && process.platform !== 'win32') gui.push(s);
      else {
        const real = s.mode === 'native' || s.desktopMode === 'offline';
        if (real && !versionFor(s)) outcomes.set(s.id, unavailable('Trusted installed CLI or readable version not found'));
        else if (s.terminal) pty.push(s);
        else if (s.desktop) gui.push(s);
        else outcomes.set(s.id, await cargo(dir, s, real ? versionFor(s) : null));
      }
    } catch (error) {
      outcomes.set(s.id, verdict('fail', `Unable to complete check (${error.code ?? error.name})`));
    }
  }
  for (const [group, drive] of [[pty, terminal], [gui, desktop]]) if (group.length) {
    try { for (const [id, row] of await drive(dir, group, versions)) outcomes.set(id, row); }
    catch { for (const { id } of group) outcomes.set(id, verdict('fail', 'Driver failed before completing evidence')); }
  }
  const end = identity();
  if (end.revision !== info.revision || end.dirty !== info.dirty) info.dirty = true;
  const observations = selected.flatMap(s => observation(s, outcomes.get(s.id), info));
  const safeOutcomes = new Map([...outcomes].map(([id, row]) => [id, row.visual === 'pending' ? unavailable('Visual review pending') : row]));
  save(dir, 'run.json', { ...info, results: Object.fromEntries(outcomes), observations });
  save(dir, 'matrix.json', { ...info, observations, ...matrix(safeOutcomes) });
  for (const [id, row] of outcomes) console.log(`${row.status.padEnd(11)} ${id}${row.reason ? `: ${row.reason}` : ''}`);
  if (stop.signal.aborted || selected.some(s => outcomes.get(s.id)?.status !== 'pass')) process.exitCode = 1;
}

function certify() {
  const info = identity();
  const output = newRun();
  const outcomes = new Map();
  const observations = [];
  const rejections = [];
  for (const arg of inputs) {
    const dir = resolve(arg);
    try {
      const run = json(dir, 'run.json');
      if (run.schema !== 1 || !sameBuild(info, run)) throw Error('Expected clean evidence for this revision, platform and architecture');
      for (const [id, row] of Object.entries(run.results)) {
        const s = scenarios.find(s => s.id === id);
        if (!s || outcomes.has(id)) throw Error(`Unknown or duplicate scenario ${id}`);
        let result = unavailable('No recorded evidence');
        if (row.status === 'pass' && row.evidence) {
          const summary = JSON.parse(artifact(dir, row.evidence));
          const artifactDir = dirname(resolve(dir, row.evidence));
          result = verify(summary, s, run, row, artifactDir);
        } else if (row.status !== 'pass') result = verify(null, s, run, row, dir);
        outcomes.set(id, result);
        observations.push(...observation(s, { ...row, ...result, evidence: row.evidence ? join(dir, row.evidence) : null }, info));
      }
    } catch (e) { rejections.push({ run: relative(process.cwd(), dir), reason: e.message }); }
  }
  const result = matrix(outcomes, opts.review && {
    dir: resolve(opts.review), build: info, packet: json(opts.review, 'admission-review.json'),
  });
  const certified = result.certified && !rejections.length;
  save(output, 'matrix.json', { schema: 1, ...info, observations, ...result, certified, rejections });
  const blockers = result.rows.filter(row => row.status !== 'pass').length;
  console.log(certified ? 'Certified' : `Not certified: ${blockers} admission lanes open, ${rejections.length} rejected run(s)`);
  if (!certified) process.exitCode = 1;
}

if (opts.help) console.log(help);
else if (mode === 'list' && !inputs.length) {
  for (const s of scenarios) console.log(`${s.mode}\t${s.id}\t${s.contracts.join(',')}\t${s.description}`);
} else if (mode === 'certify' && inputs.length && !opts.only && !opts.timings && !opts['dsh-launcher'] && !opts['claude-executable']) {
  certify();
} else if (!inputs.length && !opts.review && (modes.includes(mode) || Object.hasOwn(preset, mode))) {
  for (const key of ['dsh-launcher', 'claude-executable']) {
    if (opts[key] !== undefined && !isAbsolute(opts[key])) throw Error(`--${key} requires an absolute path`);
  }
  await collect();
} else throw Error(help);