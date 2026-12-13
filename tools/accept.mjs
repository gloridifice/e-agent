#!/usr/bin/env node
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { terminalCase, terminate } from './acceptance/terminal.mjs';
import { command, handled, route, settings } from './acceptance/pi.mjs';
import { runCodex } from './acceptance/codex.mjs';
import { antigravity, dsh } from './acceptance/acp.mjs';

const root = path.resolve(import.meta.dirname, '..');
const terminal = { settings, 'pi-handled': handled, 'pi-command': command, 'pi-route': route,
  codex: runCodex, 'antigravity-tui': antigravity, 'dsh-tui': dsh };
const peers = {
  'antigravity-tui': { pkg: 'e-agent', test: 'antigravity_native', workspace: 'shared-acp' },
  'dsh-tui': { pkg: 'e-server', test: 'dsh_acp' },
};
const cargo = (...args) => ['cargo', 'test', '--locked', ...args];
const checks = {
  'pi-ipc': [cargo('-p', 'e-agent', '--test', 'pi_shared'),
    [process.execPath, '--test', 'crates/e-server/tests/pi_managed_targets.test.mjs']],
  'codex-ipc': ['shared-children', 'shared-routes', 'shared-steering', 'shared-mcp', 'idle-shutdown']
    .map(name => cargo('-p', 'e-agent', '--test', 'codex_native', '--', name)),
  antigravity: ['shared', 'managed'].map(name => cargo('-p', 'e-agent', '--test', 'antigravity_native', '--', name)),
  'dsh-acp': [cargo('-p', 'e-server', '--test', 'dsh_acp')],
  bridge: [
    [process.execPath, 'tools/sync-protocol-contract.mjs', '--check'],
    [process.execPath, 'tools/sync-release-assets.mjs', '--check'],
    [process.execPath, '--test', '--experimental-test-isolation=none', 'test/*.test.js'],
  ],
  architecture: [cargo('-p', 'e-server', '--test', 'architecture')],
  keys: [cargo('-p', 'e-tui', '--lib', 'key_mapping')],
  rendering: [cargo('-p', 'e-tui', '--lib', 'ui::main_pane_tests')],
};
const modules = [...Object.keys(terminal), ...Object.keys(checks)];
const { values } = parseArgs({ options: {
  only: { type: 'string' }, out: { type: 'string' }, 'no-build': { type: 'boolean' }, help: { type: 'boolean' },
} });
if (values.help) {
  console.log(`node tools/accept.mjs [--only tui|<comma-separated modules>] [--out <parent directory>] [--no-build]
Default: build both binaries, drive the native offline TUI scenarios, then run all applicable integration checks.
TUI: ${Object.keys(terminal).join(', ')}\nChecks: ${Object.keys(checks).join(', ')}`);
  process.exit(0);
}
const selected = values.only === undefined ? modules : values.only === 'tui' ? Object.keys(terminal) : values.only.split(',');
if (selected.some(name => !modules.includes(name)) || new Set(selected).size !== selected.length) {
  throw Error('Expected distinct module names. See --help.');
}
const parent = path.resolve(values.out ?? os.tmpdir());
mkdirSync(parent, { recursive: true });
const dir = mkdtempSync(path.join(parent, 'e-accept-'));
const bin = path.resolve(root, process.env.CARGO_TARGET_DIR ?? 'target', 'debug');
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
const metadata = { revision: git('rev-parse', 'HEAD'), dirty: !!git('status', '--porcelain'),
  platform: process.platform, node: process.version };
const stop = new AbortController();
for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => stop.abort(Error(name)));
const results = [];
let sequence = 0;
function report(module, event, data = {}, screen) {
  const row = { seq: ++sequence, time: new Date().toISOString(), module, event, ...data };
  if (screen !== undefined) {
    row.frame = `${row.seq}-${module}.txt`;
    writeFileSync(path.join(dir, row.frame), `${screen}\n`);
  }
  appendFileSync(path.join(dir, 'events.jsonl'), `${JSON.stringify(row)}\n`);
  if (event !== 'frame') console.log(`[${module}] ${event}`, data.description ?? data.error ?? '');
}

async function runCheck(module, [file, ...args], target) {
  const cwd = module === 'bridge' && args[0] === '--test' ? path.join(root, 'bridge') : root;
  const log = path.join(dir, `${module}.log`);
  report(module, 'command', { description: `${path.basename(file)} ${args.join(' ')}` });
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^EAGENT_/i.test(key)));
  const child = spawn(file, args, { cwd, env, windowsHide: true, detached: process.platform !== 'win32', stdio: ['ignore', 'pipe', 'pipe'] });
  let artifacts = '';
  child.stderr.on('data', chunk => appendFileSync(log, chunk));
  child.stdout.setEncoding('utf8').on('data', chunk => {
    if (target) artifacts += chunk;
    else appendFileSync(log, chunk);
  });
  try {
    const signal = AbortSignal.any([stop.signal, AbortSignal.timeout(600_000)]);
    const [code] = await once(child, 'close', { signal });
    if (code !== 0) throw Error(`Exit ${code}; see ${path.basename(log)}`);
    if (target) {
      for (const line of artifacts.trim().split('\n')) {
        const artifact = JSON.parse(line);
        if (artifact.target?.name === target && artifact.executable) return artifact.executable;
      }
      throw Error(`Missing compiled test peer: ${target}`);
    }
  } finally { await terminate(child); }
}

const build = !values['no-build'] && selected.some(name => Object.hasOwn(terminal, name));
if (build) checks.build = [['cargo', 'build', '--locked', '-p', 'e-agent', '--bins']];
report('run', 'start', { ...metadata, selected, build });
console.log(`Evidence: ${dir}`);
for (const name of build ? ['build', ...selected] : selected) {
  const scenario = terminal[name];
  const peer = peers[name];
  let kind = 'check';
  if (peer) kind = 'pty-protocol-fixture';
  else if (scenario) kind = name === 'settings' ? 'pty' : 'native-pty-loopback';
  else if (['pi-ipc', 'codex-ipc', 'antigravity', 'dsh-acp'].includes(name)) kind = 'protocol-fixture';
  const start = Date.now();
  const entry = { name, kind };
  const log = (event, data, frame) => report(name, event, data, frame);
  log('start', { kind });
  try {
    if (stop.signal.aborted || (scenario && results[0]?.name === 'build' && results[0].status !== 'pass')) {
      entry.status = 'blocked';
    } else if (name.startsWith('dsh-') && process.platform !== 'win32') {
      if (values.only && values.only !== 'tui') throw Error('DSH ACP requires Windows');
      entry.status = 'skip';
      entry.description = 'DSH ACP requires Windows';
    } else {
      if (scenario) {
        let fixture;
        if (peer) {
          const executable = await runCheck(name, cargo('-p', peer.pkg, '--test', peer.test,
            '--no-run', '--message-format=json-render-diagnostics'), peer.test);
          fixture = { ...peer, executable };
        }
        const signal = AbortSignal.any([stop.signal, AbortSignal.timeout(90_000)]);
        await terminalCase({ bin, log, signal, fixture }, scenario);
      } else {
        for (const check of checks[name]) {
          stop.signal.throwIfAborted();
          await runCheck(name, check);
        }
      }
      entry.status = 'pass';
    }
  } catch (error) {
    entry.status = 'fail';
    entry.error = error.message.slice(0, 1000);
  }
  entry.elapsedMs = Date.now() - start;
  results.push(entry);
  log(entry.status, entry);
}
const ok = !stop.signal.aborted && results.every(r => r.status === 'pass' || r.status === 'skip');
writeFileSync(path.join(dir, 'summary.json'), JSON.stringify({ ...metadata, ok, results }, null, 2) + '\n');
report('run', 'end', { ok });
// ConPTY's node-pty 1.1 socket worker can keep the event loop alive after the children exit.
process.exit(ok ? 0 : 1);
