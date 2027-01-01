#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { launch, launchAcceptance } from '../.agents/skills/desktop-hidden-test/scripts/desktop.mjs';
import { checkRoute, digest, plan, validate } from './acceptance/desktop-plan.mjs';
import { exercise, Verdict } from './acceptance/desktop-cases.mjs';
import { assessModels } from './acceptance/desktop-models.mjs';
import { isolated, loopback } from './acceptance/desktop-loopback.mjs';
import { evidence, report, save } from './acceptance/desktop-evidence.mjs';

const root = resolve(import.meta.dirname, '..');
const target = resolve(root, process.env.CARGO_TARGET_DIR ?? 'target');
const bin = join(target, 'desktop-acceptance');
const exe = join(bin, 'e-desktop.exe');
const binaries = [exe, join(bin, 'e-server.exe')];
const read = (file) => JSON.parse(readFileSync(file, 'utf8'));
const print = (data) => console.log(JSON.stringify(data, null, 2));
const help = `node tools/desktop-accept.mjs <command>
  build                                      compile and stage the debug pair
  doctor                                     check tools, native installation and GPUI
  discover --out DIR                         prompt-free inventory.json
  compatibility --out DIR [--reference FILE] [--cursor-workspace DIR] idle sessions only
  plan --mode fixture|offline|live --out DIR [--inventory FILE --selection FILE] [--only CASE,...] [--suite smoke|full]
  run --plan FILE [--live DIGEST] [--out DIR]
  review DIR [--failed]                      read-only; honors optional review.json
Live mode requires approved selection, limits and digest. No mode installs or logs in.`;
const {
  positionals: [cmd, arg],
  values: opts,
} = parseArgs({
  allowPositionals: true,
  options: {
    ...Object.fromEntries(
      ['mode', 'inventory', 'selection', 'suite', 'only', 'out', 'plan', 'live', 'reference', 'cursor-workspace'].map((k) => [
        k,
        { type: 'string' },
      ]),
    ),
    failed: { type: 'boolean' },
    help: { type: 'boolean' },
  },
});
function exec(file, args, extra = {}) {
  return execFileSync(file, args, {
    encoding: 'utf8',
    cwd: root,
    timeout: 15000,
    maxBuffer: 8 << 20,
    windowsHide: true,
    stdio: ['ignore', 'pipe', 'pipe'],
    ...extra,
  }).trim();
}
function buildId() {
  const hash = createHash('sha256');
  for (const name of [
    'desktop-accept.mjs',
    'acceptance/desktop-plan.mjs',
    'acceptance/desktop-models.mjs',
    'acceptance/desktop-cases.mjs',
    'acceptance/desktop-loopback.mjs',
    'acceptance/desktop-evidence.mjs',
    'acceptance/codex.mjs',
    '../.agents/skills/desktop-hidden-test/scripts/desktop.mjs',
  ]) {
    hash.update(readFileSync(join(import.meta.dirname, name)));
  }
  for (const path of binaries) {
    if (exec(path, ['--acceptance-build']) !== 'desktop-acceptance-v1')
      throw Error('Rebuild matching acceptance binaries');
    hash.update(readFileSync(path));
  }
  return hash.digest('hex');
}
const names = { pi: 'pi', codex: 'codex', antigravity: 'agy', claude: 'claude', cursor: 'cursor-agent', dsh: 'dsh', omp: 'omp' };
function inspectAgents(probe, env) {
  const agents = JSON.parse(
    exec(exe, [probe ? '--inventory' : '--installed'], { timeout: probe ? 145000 : 15000, env }),
  );
  for (const [id, agent] of Object.entries(agents)) {
    if (!agent.installed)
      agent.setup = `Install ${names[id]} on PATH; see doco/guides/development.md. Authenticate outside e and repeat discovery.`;
    else if (!agent.enabled) agent.setup = 'Disabled in config.toml. Ask before changing registrations.';
    else if (['failed', 'empty'].includes(agent.status))
      agent.setup = `Check ${names[id]} version and sign-in outside e, then repeat discovery.`;
  }
  return agents;
}
function discover() {
  const agents = inspectAgents(true);
  const data = { build: buildId(), created: new Date().toISOString(), agents };
  return { ...data, id: digest(data) };
}
function cliVersion(id) {
  const override = process.env[`EAGENT_${['dsh', 'omp'].includes(id) ? id.toUpperCase() + '_ACP' : id.toUpperCase()}_EXECUTABLE`];
  try {
    const output = exec('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
      '$p = (Get-Command -CommandType Application -Name $env:E_ACCEPT_CLI -ErrorAction Stop | Select-Object -First 1).Source; & $p --version; exit $LASTEXITCODE'],
      { env: { ...process.env, E_ACCEPT_CLI: override ?? names[id] } });
    return output.match(/\b\d+\.\d+\.\d+(?:[-+][a-zA-Z0-9.-]+)?\b/)?.[0] ?? null;
  } catch { return null; }
}
function compatibility(dir, inventory) {
  const reference = opts.reference ? read(opts.reference) : {};
  const agents = {};
  for (const id of Object.keys(reference))
    if (!Object.hasOwn(inventory.agents, id)) throw Error(`Unknown reference agent: ${id}`);
  for (const [backend, agent] of Object.entries(inventory.agents)) {
    const version = agent.enabled && agent.installed ? cliVersion(backend) : null;
    function inspect(model, switchTo = null) {
      try {
        return JSON.parse(exec(exe, ['--inspect-model'], {
          input: JSON.stringify([{ backend, model }, switchTo,
            backend === 'cursor' && opts['cursor-workspace'] ? resolve(opts['cursor-workspace']) : null]),
          stdio: ['pipe', 'pipe', 'pipe'], timeout: 55000,
        }));
      } catch { return { error: 'session helper failed or timed out' }; }
    }
    agents[backend] = assessModels(agent, version, inspect, reference[backend]);
    console.log(`${backend} ${version ?? '-'}: ${agents[backend].status}`);
  }
  const rows = Object.values(agents);
  const status = rows.some((r) => r.status === 'FAIL') ? 'FAIL' : rows.some((r) => r.status === 'BLOCKED') ? 'BLOCKED'
    : rows.some((r) => r.status === 'PASS') ? 'PASS' : 'SKIPPED';
  save(join(dir, 'compatibility.json'), { status, inventory: inventory.id, build: inventory.build,
    created: inventory.created, revision: exec('git', ['rev-parse', 'HEAD']), dirty: !!exec('git', ['status', '--porcelain']),
    inference: 'SKIPPED', agents });
  if (status !== 'PASS') process.exitCode = 1;
}
function desktopEnv() {
  return Object.fromEntries(
    Object.entries(process.env).filter(
      ([k]) => !/^EAGENT_/i.test(k) || /^EAGENT_(PI|CODEX|CLAUDE|ANTIGRAVITY|CURSOR|DSH_ACP|OMP_ACP)_EXECUTABLE$/i.test(k),
    ),
  );
}
async function fixture(ctx) {
  const sidebar = ctx.kind === 'sidebar-agents';
  const actions = sidebar
    ? [
        ['click', 110, 316, 'Select second chat'],
        ['move', 100, 360, 'Hover Keyboard'],
        ['move', 300, 420, 'Restore branch'],
      ]
    : [
        ['click', 920, 190, 'Reveal synthetic data'],
        ['click', 370, 179, 'Select Cargo'],
        ['click', 370, 199, 'Protected row masked again'],
      ];
  await ctx.capture('Initial state');
  const px = (n) => Math.round(n * ctx.desk.ready.scale);
  if (ctx.desk.ready.width !== px(1200) || ctx.desk.ready.height !== px(800))
    throw new Verdict('unexpected fixture layout');
  for (const [op, x, y, label] of actions) {
    ctx.step(label);
    await ctx.desk.send({ op, x: px(x), y: px(y) });
    await ctx.capture(label);
  }
}

async function runCase(c, summary, dir, signal) {
  const hosted = summary.mode === 'live',
    demo = summary.mode === 'fixture';
  const row = { id: c.id, status: 'running', confirmed: [], requested: c.policy };
  summary.results.push(row);
  const proof = evidence(dir, row, hosted);
  const scratch = mkdtempSync(join(tmpdir(), 'e-qa-'));
  // Desktop requires the case home directly under TEMP. Native helpers also write alongside it.
  const home = join(scratch, 'e-desktop-case-home');
  const cwd = join(home, 'work');
  const env = hosted ? desktopEnv() : isolated(home);
  env.TEMP = env.TMP = scratch;
  env.EAGENT_CONFIG_DIR = join(home, 'config');
  env.EAGENT_ACCEPTANCE_FRAMES = home;
  let stop, desk;
  const ctx = {
    ...c,
    ...proof,
    hosted,
    required: [],
    cwd,
    row,
    ledger: () => JSON.parse(exec(exe, ['--ledger'], { cwd, env, timeout: 5000 })),
  };
  try {
    mkdirSync(home);
    mkdirSync(cwd);
    ctx.step('launch');
    if (demo) {
      mkdirSync(env.EAGENT_CONFIG_DIR);
      desk = await launch({ exe, env, cwd, signal, fixture: `crates/e-desktop/fixtures/${c.kind}.json` });
    } else {
      env.EAGENT_ACCEPTANCE = JSON.stringify(c.policy);
      env.EAGENT_ACCEPTANCE_MODE = summary.mode;
      if (!hosted) stop = await loopback(ctx, env);
      desk = await launchAcceptance({ exe, cwd, env, signal });
    }
    ctx.desk = desk;
    row.dimensions = [desk.ready.width, desk.ready.height, desk.ready.scale];
    ctx.capture = async (name) => {
      const png = await desk.shot(260);
      if (hosted) {
        const s = await desk.send({ op: 'observe' });
        if (s.error || s.chat?.failure || s.chat?.decision) return;
      }
      proof.add(name, png);
    };
    if (demo) await fixture(ctx);
    else {
      await exercise(ctx);
      const actions = readFileSync(join(home, 'admissions.jsonl'), 'utf8')
        .trim()
        .split('\n')
        .map((s) => JSON.parse(s));
      row.actions = actions.map((x) => x.kind);
      row.denied = actions.filter((x) => !x.allowed).map((x) => x.kind);
      if (
        row.denied.join(',') !== (c.kind === 'guard' ? 'command,child,session' : '') ||
        row.actions.filter((k) => k === 'send').length !== c.policy.sends.length
      )
        throw new Verdict('admission count or policy violation');
      for (const name of ctx.required)
        if (!row.actions.includes(name)) throw new Verdict(`missing ${name} evidence`);
      if (!hosted && [...c.policy.sends, ...c.policy.children].some(r => r.backend === 'dsh')) {
        if (!ctx.dshRequests) throw new Verdict('DSH did not use the loopback Messages endpoint');
        row.dshRequests = ctx.dshRequests;
      }
    }
    const status = await desk.send({ op: 'status' });
    if (!status.hidden || status.pid !== desk.ready.pid) throw new Verdict('window isolation failed');
    row.status = 'pass';
  } catch (e) {
    row.status = e instanceof Verdict ? e.status : 'fail';
    row.reason = signal.aborted ? 'deadline or interruption' : e instanceof Verdict ? e.message : 'runner error';
    if (!hosted) console.error(e.message.slice(0, 300));
    if (!hosted && desk) await ctx.capture('Failure').catch(() => {});
  } finally {
    try {
      await desk?.close();
    } catch {
      row.status = 'fail';
      row.reason ??= 'desktop shutdown failed';
    }
    stop?.();
    if (row.status === 'pass' && signal.aborted) {
      row.status = 'fail';
      row.reason = 'deadline or interruption';
    }
    if (row.status === 'pass' && ctx.verifyRecords) {
      try {
        ctx.verifyRecords(JSON.parse(exec(exe, ['--records'], { cwd, env })));
      } catch (e) {
        row.status = 'fail';
        row.reason = e instanceof Verdict ? e.message : 'history inspection failed';
      }
    }
    try {
      await rm(scratch, { recursive: true, force: true, maxRetries: 12 });
      row.cleanup = true;
    } catch (error) {
      row.cleanup = false;
      row.status = 'fail';
      row.reason = [row.reason, 'scratch cleanup failed'].filter(Boolean).join('; ');
      console.error('Inspect scratch:', scratch, error.code, error.syscall);
    }
    try {
      proof.finish();
    } catch (e) {
      if (!hosted) console.error(e.message.slice(0, 500));
      row.status = row.status === 'blocked' ? 'blocked' : 'fail';
      row.reason ??= 'capture failed';
    }
    proof.step(row.step, { outcome: row.status, reason: row.reason });
  }
  console.log(`${row.id}: ${row.status} ${row.reason ?? ''}`);
}

async function run(saved) {
  validate(saved, buildId(), opts.live);
  if (saved.mode === 'live') {
    if (!(Math.abs(Date.now() - Date.parse(saved.inventory.created)) < 86400000))
      throw Error('Live plan has expired; rediscover');
    const current = discover();
    for (const [id, choice] of Object.entries(saved.selection.routes)) {
      const reason = checkRoute(id, choice, current.agents[id]);
      if (reason) throw Error(`Replan ${id}: ${reason}`);
    }
  }
  const parent = resolve(opts.out ?? tmpdir());
  mkdirSync(parent, { recursive: true });
  const dir = mkdtempSync(join(parent, 'desktop-qa-'));
  const installed = saved.mode === 'offline' ? inspectAgents(false, {
    ...isolated(dir), EAGENT_CONFIG_DIR: join(dir, 'inventory-config'),
  }) : null;
  const git = (...args) => exec('git', args);
  const summary = {
    revision: git('rev-parse', 'HEAD'),
    dirty: !!git('status', '--porcelain'),
    build: saved.build,
    mode: saved.mode,
    peer: { offline: 'native-cli-loopback', fixture: 'demo', live: 'native-cli' }[saved.mode],
    plan: saved.digest,
    limits: saved.limits,
    excluded: saved.excluded,
    status: 'running',
    results: [],
  };
  console.log(`Evidence: ${dir}`);
  const stop = new AbortController();
  for (const sig of ['SIGINT', 'SIGTERM']) process.once(sig, () => stop.abort());
  const total = AbortSignal.any([stop.signal, AbortSignal.timeout(saved.limits.seconds * 1000)]);
  report(dir, summary);
  let unsafeCleanup = false;
  for (const c of saved.cases) {
    const missing =
      installed && [...c.policy.sends, ...c.policy.children, ...c.policy.sessions].find((r) => !installed[r.backend]?.installed);
    if (missing) {
      summary.results.push({
        id: c.id,
        status: 'blocked',
        reason: installed[missing.backend].setup,
        visual: 'unreviewable',
      });
    } else if (total.aborted || unsafeCleanup) {
      summary.results.push({ id: c.id, status: 'blocked', reason: 'run interrupted or unsafe cleanup' });
    } else
      await runCase(
        c,
        summary,
        dir,
        AbortSignal.any([total, AbortSignal.timeout(saved.limits.caseSeconds * 1000)]),
      );
    unsafeCleanup ||= summary.results.at(-1)?.cleanup === false;
    report(dir, summary);
  }
  summary.status = !total.aborted && summary.results.every((r) => r.status === 'pass') ? 'pass' : 'fail';
  report(dir, summary);
  if (summary.status !== 'pass') process.exitCode = 1;
}

async function main() {
  if (opts.help || !cmd) return console.log(help);
  if (cmd === 'review') {
    const summary = read(join(arg, 'summary.json'));
    let reviews = {};
    try {
      reviews = read(join(arg, 'review.json'));
    } catch (e) {
      if (e.code !== 'ENOENT') throw e;
    }
    const results = summary.results
      .map((r) => ({ ...r, visual: reviews[r.id] ?? r.visual }))
      .sort((a, b) => Number(a.status === 'pass') - Number(b.status === 'pass'));
    return print({
      ...summary,
      results: opts.failed ? results.filter((r) => r.status !== 'pass' || r.visual?.status === 'issue') : results,
    });
  }
  if (process.platform !== 'win32') throw Error('An interactive Windows session with DirectX is required');
  if (cmd === 'build') {
    execFileSync(
      'cargo',
      [
        'build',
        '--locked',
        '--profile',
        'acceptance',
        '--config',
        'profile.acceptance.inherits="dev"',
        '--config',
        'profile.acceptance.debug=0',
        '-p',
        'e-desktop',
        '--bin',
        'e-desktop',
        '-p',
        'e-agent',
        '--bin',
        'e-server',
        '--features',
        'e-desktop/acceptance',
      ],
      { cwd: root, stdio: 'inherit' },
    );
    mkdirSync(bin, { recursive: true });
    for (const name of ['e-desktop.exe', 'e-server.exe'])
      copyFileSync(join(target, 'acceptance', name), join(bin, name));
    return print({ bin, build: buildId() });
  }
  if (cmd === 'doctor') {
    const status = { node: process.version };
    if (Number(process.versions.node.split('.')[0]) < 24) {
      status.nodeRequirement = 'Install Node.js 24 or newer';
      process.exitCode = 1;
    }
    for (const [tool, flag] of [
      ['cargo', '--version'],
      ['ffmpeg', '-version'],
    ]) {
      try {
        status[tool] = exec(tool, [flag]).split('\n')[0];
      } catch {
        status[tool] = 'missing';
        process.exitCode = 1;
      }
    }
    try {
      status.build = buildId();
      status.agents = inspectAgents(false);
      const dir = mkdtempSync(join(tmpdir(), 'desktop-check-'));
      try {
        const desk = await launch({
          exe,
          env: { ...isolated(dir), EAGENT_CONFIG_DIR: dir, EAGENT_ACCEPTANCE_FRAMES: dir },
        });
        try {
          status.gpui = desk.ready;
          await desk.shot();
        } finally {
          await desk.close();
        }
      } finally {
        rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
      }
    } catch {
      status.error = 'Run build, check installed binaries and interactive Windows graphics';
      process.exitCode = 1;
    }
    return print(status);
  }
  if (cmd === 'run') return run(read(opts.plan));
  if (!opts.out || !['plan', 'discover', 'compatibility'].includes(cmd)) throw Error(help);
  const dir = resolve(opts.out);
  mkdirSync(dir, { recursive: true });
  if (cmd === 'discover' || cmd === 'compatibility') {
    const inventory = discover();
    save(join(dir, 'inventory.json'), inventory);
    if (cmd === 'compatibility') return compatibility(dir, inventory);
    return print(inventory);
  }
  const build = buildId();
  const inventory = opts.inventory && read(opts.inventory);
  if (opts.mode === 'live') {
    if (!opts.selection) throw Error('Live planning requires --selection FILE');
    const { id, ...body } = inventory ?? {};
    if (
      body.build !== build ||
      digest(body) !== id ||
      !(Math.abs(Date.now() - Date.parse(body.created)) < 86400000)
    )
      throw Error('Missing, modified or stale inventory; rediscover');
  }
  const data = plan({ ...opts, build, inventory, selection: opts.selection && read(opts.selection) });
  save(join(dir, 'plan.json'), data);
  print({
    dir,
    digest: data.digest,
    sends: data.sends,
    launches: data.launches,
    limits: data.limits,
    children: data.cases.reduce((n, c) => n + c.policy.children.length, 0),
    commands: data.cases.reduce((n, c) => n + c.policy.commands.length, 0),
    independent: data.cases.reduce((n, c) => n + c.policy.sessions.length, 0),
    cases: data.cases.map((c) => c.id),
    blocked: data.blocked,
    excluded: data.excluded,
  });
  if (data.blocked.length) process.exitCode = 1;
}
main().catch((e) => {
  console.error(e.status != null ? 'External command failed; run doctor and verify configuration' : e.message);
  process.exitCode = 1;
});
