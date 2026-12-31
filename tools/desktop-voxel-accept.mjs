#!/usr/bin/env node
import { execFileSync, execFile } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { appendFileSync, copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { basename, delimiter, dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs, promisify } from 'node:util';
import { launchAcceptance } from '../.agents/skills/desktop-hidden-test/scripts/desktop.mjs';
import { isolated, loopback } from './acceptance/desktop-loopback.mjs';
import { offline } from './acceptance/desktop-plan.mjs';
import { inside, probeMcp, serveGame, startMcp } from './acceptance/voxel-browser.mjs';
import { batchFor, currentRound, hash, planDigest, planVersion, roundDirectory, verifyPlan, withRoundGate } from './acceptance/voxel-round.mjs';

const repo = resolve(import.meta.dirname, '..');
const parent = resolve(repo, '../e-agent-tui_worktrees/waf-live-audit');
const bin = resolve(repo, process.env.CARGO_TARGET_DIR ?? 'target', 'desktop-acceptance');
const exe = join(bin, 'e-desktop.exe');
const stock = join(import.meta.dirname, 'desktop-accept.mjs');
const rows = [
  ['pi', 'deepseek', 'deepseek-flash', 'low', 'p'], ['codex', 'openai', 'gpt-6-luna', 'low', 'c'],
  ['antigravity', 'antigravity', 'gemini-4-hydrogen-low', null, 'a'], ['dsh', 'deepseek-official', 'deepseek-v4-flash', 'low', 'd'],
  ['claude', 'claude', 'claude-opus-4-8[1m]', null, 'l'], ['cursor', 'cursor', null, null, 'u'],
].map(([agent, provider, model, effort, mark], i) => ({ agent, id: `0${i + 1}-${agent}`, provider, model, effort, mark }));
const msLimit = 1_200_000;
const cursorId = '06-cursor', cursorGate = 'awaiting-product-trust-and-native-mcp';
const interrupted = new AbortController();
for (const name of ['SIGINT', 'SIGTERM']) process.once(name, () => interrupted.abort(Error('supervisor interrupted')));
const json = file => JSON.parse(readFileSync(file, 'utf8'));
const save = (file, data) => writeFileSync(file, `${JSON.stringify(data, null, 2)}\n`);
const hashFile = file => hash(readFileSync(file));
const lines = file => existsSync(file) ? readFileSync(file, 'utf8').split('\n').filter(l => l.trim()).map(l => JSON.parse(l)) : [];
const childExec = promisify(execFile);
class AuditFailure extends Error {}
const check = (ok, message) => { if (!ok) throw new AuditFailure(message); };
const route = ({agent, provider, model, effort}) => ({ backend: agent, model: { provider, model, reasoning_effort: effort } });
const sameRoute = (seen, wanted) => seen?.backend === wanted.backend && seen.model?.provider === wanted.model.provider &&
  seen.model.model === wanted.model.model && (wanted.model.reasoning_effort == null || seen.model.reasoning_effort === wanted.model.reasoning_effort);
const exec = (file, args, opts = {}) => execFileSync(file, args, { cwd: repo, encoding: 'utf8', windowsHide: true,
  stdio: ['ignore', 'pipe', 'pipe'], timeout: 15000, ...opts }).trim();
function cliEvidence(agent) {
  const override = process.env[`EAGENT_${agent === 'dsh' ? 'DSH_ACP' : agent.toUpperCase()}_EXECUTABLE`];
  const name = override ?? ({ antigravity: 'agy.exe', codex: 'codex.exe', claude: 'claude.exe',
    cursor: join(process.env.LOCALAPPDATA, 'cursor-agent', 'cursor-agent.cmd'), pi: 'pi.cmd', dsh: 'dsh.cmd' })[agent];
  try {
    const value = exec('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
      "$p=(Get-Command -CommandType Application -Name $env:E_VOXEL_CLI -ErrorAction Stop|Select-Object -First 1).Source; Write-Output $p; & $p --version"],
    { env: { ...process.env, E_VOXEL_CLI: name } });
    const [path, ...out] = value.split(/\r?\n/);
    const version = out.join('\n').match(/\b\d{1,4}\.\d+\.\d+(?:-[a-zA-Z0-9.]+)?\b/)?.[0];
    return version ? { version, launcherSha256: hashFile(path) } : null;
  } catch { return null; }
}
function cursorCliEvidence() {
  // Identify the same absolute locator and Windows package the adapter will use.
  // Do not run the installer shim: it can promote a staged update.
  try {
    const path = process.env.EAGENT_CURSOR_EXECUTABLE ?? (process.env.PATH ?? '').split(delimiter)
      .filter(isAbsolute).flatMap(dir => ['cursor-agent.exe', 'cursor-agent.cmd'].map(name => join(dir, name)))
      .find(file => statSync(file, { throwIfNoEntry: false })?.isFile());
    if (!path || !isAbsolute(path) || !/\.(?:cmd|exe)$/i.test(path)) return null;
    const fileId = file => ({ path: realpathSync(file), sha256: hashFile(file) });
    let program = path, entry, packageLauncher;
    if (/\.cmd$/i.test(path)) {
      const adjacent = dirname(path), versions = join(adjacent, 'versions');
      const packageFiles = dir => ['cursor-agent.cmd', 'node.exe', 'index.js'].map(name => join(dir, name));
      const complete = files => files.every(file => statSync(file, { throwIfNoEntry: false })?.isFile());
      let files = packageFiles(adjacent);
      if (!complete(files)) {
        // Fail closed on ambiguity instead of implementing another version selector.
        const dirs = readdirSync(versions).filter(name => /^\d{1,4}\.\d{1,4}\.\d{1,4}-(?:\d{1,4}-\d{1,4}-\d{1,4}-)?[a-f0-9]+$/i.test(name));
        if (dirs.length !== 1) return null;
        files = packageFiles(join(versions, dirs[0]));
        if (!complete(files)) return null;
      }
      [packageLauncher, program, entry] = files;
    }
    const version = exec(program, [...(entry ? [entry] : []), '--version']);
    if (!/^\d{1,4}\.\d+\.\d+(?:-[\w.-]+)?$/.test(version)) return null;
    return { version, locator: path, launcher: fileId(path), program: fileId(program),
      packageLauncher: packageLauncher ? fileId(packageLauncher) : null, entry: entry ? fileId(entry) : null };
  } catch { return null; }
}
function scopedConfig(config, enabled) {
  mkdirSync(config);
  writeFileSync(join(config, 'config.toml'), `[agents]\ndisabled = ${JSON.stringify(rows.filter(r => !enabled.includes(r.agent)).map(r => r.agent))}\n`, { flag: 'wx' });
}
const limitsFor = (count, freshTrust) => ({ rowMs: msLimit, totalMs: count * msLimit, sendsPerAgent: 1, managed: 0,
  desktopWindows: count, workspaces: count, nativeParentStarts: count + Number(freshTrust), productTrustRetries: Number(freshTrust) });
const exactCursor = candidate => sameRoute(candidate, route({ ...rows.at(-1), model: 'default' })) && candidate.model.reasoning_effort === null;
function detachedAuto(agent) {
  const seen = agent?.discovered?.filter(m => m.model === 'default' || /^auto$/i.test(m.name ?? ''));
  return agent?.status === 'ready' && seen?.length === 1 && seen[0].provider === 'cursor' && seen[0].name === 'Auto'
    && seen[0].model === 'default' && seen[0].efforts?.length === 0
    && agent.models?.filter(m => m.model === 'default').length === 1
    && agent.models.some(m => m.provider === 'cursor' && m.model === 'default' && m.efforts?.length === 0) ? seen[0] : null;
}
function checkRoot(path) {
  check(inside(realpathSync(parent), realpathSync(path)), 'use an audit directory inside waf-live-audit');
}
function identify(deps) {
  const paths = ['node_modules/@playwright/mcp/package.json', 'node_modules/@playwright/mcp/cli.js',
    'node_modules/playwright-core/package.json', 'node_modules/playwright-core/lib/coreBundle.js', 'node_modules/playwright-core/browsers.json',
    'node_modules/three/build/three.module.js', 'node_modules/three/build/three.core.js', 'node_modules/three/LICENSE', 'package-lock.json'];
  const pkg = json(join(deps, paths[0])), three = json(join(deps, 'node_modules/three/package.json'));
  check(pkg.name === '@playwright/mcp' && pkg.version === '0.0.86' && three.version === '0.180.0', 'expected pinned Microsoft Playwright MCP and Three.js');
  const browser = json(join(deps, paths[4])).browsers.find(b => b.name === 'chromium-headless-shell');
  const shell = join(deps, 'browser', `chromium_headless_shell-${browser.revision}`, 'chrome-headless-shell-win64', 'chrome-headless-shell.exe');
  return { deps, mcp: pkg.version, three: three.version, browser: browser.browserVersion, shell: hashFile(shell),
    depsHash: hash(paths.map(p => hashFile(join(deps, p))).join()), build: hashFile(exe) + hashFile(join(bin, 'e-server.exe')),
    runner: hash([import.meta.filename, stock,
      ...['voxel-browser', 'voxel-round', 'process', 'desktop-plan', 'desktop-loopback'].map(name => join(import.meta.dirname, `acceptance/${name}.mjs`)),
      join(repo, '.agents/skills/desktop-hidden-test/scripts/desktop.mjs')].map(hashFile).join()),
    revision: exec('git', ['rev-parse', 'HEAD']) };
}
function newDir(path) { mkdirSync(path); checkRoot(path); return realpathSync(path); }
function auditLog(dir, name, start = performance.now()) {
  return (event, data = {}) => appendFileSync(join(dir, `${name}.jsonl`), JSON.stringify({ event, ms: Math.round(performance.now() - start), epochMs: Date.now(), data }) + '\n');
}
function folders(dir) {
  for (const path of ['events', 'desktop', 'desktop/original', 'browser', 'browser/original', 'browser/mcp', 'app', 'scratch']) mkdirSync(join(dir, path));
  const scratch = join(dir, 'scratch');
  const home = newDir(join(scratch, `e-desktop-case-${randomUUID()}`));
  const workspace = newDir(join(home, 'work'));
  const driver = newDir(join(home, 'driver'));
  return { home, workspace, driver, scratch, events: join(dir, 'events'),
    browser: join(dir, 'browser', 'original'), mcpOutput: join(dir, 'browser', 'mcp') };
}
function runtimeEnv({ workspace, home, scratch }, r, mcp, offlineEnv) {
  const env = offlineEnv ?? Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^EAGENT_/i.test(k) ||
    /^EAGENT_(PI|CODEX|CLAUDE|ANTIGRAVITY|CURSOR|DSH_ACP)_EXECUTABLE$/i.test(k)));
  return Object.assign(env, { EAGENT_CONFIG_DIR: join(home, 'config'), EAGENT_ACCEPTANCE_FRAMES: home,
    EAGENT_ACCEPTANCE: JSON.stringify({ sends: [r], children: [], sessions: [], commands: [] }), EAGENT_ACCEPTANCE_MODE: 'voxel',
    EAGENT_VOXEL_WORKSPACE: workspace, EAGENT_VOXEL_MCP: mcp?.url ?? '', TEMP: scratch, TMP: scratch });
}
function keepFile(source, target) {
  if (existsSync(source)) copyFileSync(source, target);
}
async function waitExited(pids) {
  const owned = [...new Set(pids.filter(p => Number.isSafeInteger(p) && p > 0))];
  const end = performance.now() + 5000;
  const alive = pid => {
    try { process.kill(pid, 0); return true; }
    catch (e) { return e.code !== 'ESRCH'; }
  };
  for (;;) {
    const remaining = owned.filter(alive);
    if (!remaining.length || performance.now() >= end) return { owned, remaining };
    await sleep(100);
  }
}
function prompt(origin) {
  return `Build an original playable HTML + Three.js voxel sandbox in this empty workspace. Give it an original setting and look, procedural or solid-color assets, visible controls, camera movement, voxel placement/removal, and reset. No existing game identity, characters, assets or interface, no sound or music, no remote assets. Use index.html at the root and import Three.js from /vendor/three.module.js; the QA runner already serves this workspace at ${origin}/ on loopback. Do not start another server or install dependencies.\n\nIn this same turn, use the app's e_tool_help to look up e_history_search and e_history_read in one call (if offered) and use the registered Microsoft Playwright MCP tools on e_voxel_playwright yourself, not shell/browser scripts, Playwright code, another MCP or another agent. Navigate to ${origin}/, check the console, then capture 01-before.png with browser_take_screenshot. Use actual keyboard/pointer MCP operations to move the camera and place a visible voxel. Capture 02-built.png, then remove a voxel and reset. Capture 03-reset.png and check console errors again. Use exactly those screenshot filenames and type png. Do not use evaluate or run_code to perform gameplay. Do not request approval, authenticate, delegate, launch other sessions or change settings.\n\nSave REPORT.md with the controls, before/after observations, console results, tool evidence filenames and any failures. Finish with a short Markdown summary with links to the running game (${origin}/), local REPORT.md and the evidence. Do not claim an unverified step passed.`;
}
function capture(dir, start) {
  const frames = [];
  function add(source, label, png, call) {
    check(png.length >= 24 && png.subarray(0, 8).equals(Buffer.from('89504e470d0a1a0a', 'hex')), 'not a PNG');
    const id = String(frames.length + 1).padStart(2, '0');
    const file = `${source}/original/${id}-${label}.png`;
    writeFileSync(join(dir, file), png, { flag: 'wx' });
    frames.push({ id, source, stage: label, file, call, sha256: hash(png), ms: Math.round(performance.now() - start) });
    save(join(dir, 'frames.json'), frames);
  }
  function finish(row) {
    const title = `${row.id} ${row.model} ${row.effort ?? ''}`;
    writeFileSync(join(dir, 'frames.md'), ['# Frame index', '', title, '',
      ...frames.map(f => `- ${f.id} [${f.stage}](${f.file}) — +${f.ms} ms, SHA-256 \`${f.sha256}\`${f.call ? `, MCP call ${f.call}` : ''}`)].join('\n') + '\n');
    if (!frames.length) return;
    const columns = 2, output = join(dir, 'contact-sheet.png');
    const label = s => s.replace(/[^a-z0-9 ._\[\]-]/gi, ' ');
    const canvas = frames.map((f,i) => `[${i}:v]scale=960:640:force_original_aspect_ratio=decrease,pad=960:676:(ow-iw)/2:36:color=0x253043,setsar=1,drawtext=fontfile=arial.ttf:text='${label(`${title} ${f.id} ${f.stage}`)}':x=12:y=8:fontsize=18:fontcolor=white[v${i}]`);
    const filter = frames.length === 1 ? canvas[0].replace(/\[v0\]$/, '[sheet]') : `${canvas.join(';')};${frames.map((_,i) => `[v${i}]`).join('')}xstack=inputs=${frames.length}:layout=${frames.map((_,i) => `${(i%columns)*964}_${Math.floor(i/columns)*680}`).join('|')}:fill=0x141923[sheet]`;
    exec('ffmpeg', ['-v','error','-filter_complex_threads','1',...frames.flatMap(f => ['-i',join(dir,f.file)]),'-filter_complex',filter,
      '-map','[sheet]','-frames:v','1','-threads','1','-y',output], { cwd: join(process.env.WINDIR, 'Fonts'), timeout: 60_000 });
  }
  return { add, finish };
}
function copyApp(workspace, app) {
  const listing = [];
  let size = 0;
  const root = realpathSync(workspace);
  function visit(path) {
    for (const e of readdirSync(path, { withFileTypes: true })) {
      if (e.name.startsWith('.') || ['node_modules', 'coverage', 'sessions'].includes(e.name) || e.isSymbolicLink()) continue;
      const source = join(path, e.name);
      if (!inside(root, realpathSync(source))) continue;
      const rel = relative(root, source);
      if (e.isDirectory()) visit(source);
      else if (e.isFile() && /\.(m?js|html|css|json|svg|png|md|txt)$/i.test(e.name)) {
        size += statSync(source).size;
        check(listing.length < 150 && size <= 32 * 1024 * 1024, 'artifact limits exceeded');
        mkdirSync(dirname(join(app, rel)), { recursive: true });
        copyFileSync(source, join(app, rel));
        listing.push({ file: rel, sha256: hashFile(join(app, rel)) });
      }
    }
  }
  visit(root);
  return listing;
}

function cursorHostedEvidence({ workspace, home, events }, mcp, require, cli) {
  const service = lines(join(home, 'service.jsonl')), starts = lines(join(home, 'launch.jsonl'));
  const names = ['native_trust_required', 'cursor_trust_refusal', 'cursor_retry_authorized', 'native_ready',
    'submission_echo', 'native_prompt_dispatched', 'native_prompt_admitted', 'native_prompt_settled'];
  const entries = Object.fromEntries(names.map(name => [name, service.filter(e => e.event === name)]));
  const one = name => entries[name].length === 1 ? entries[name][0] : null;
  const native = one('native_trust_required'), refusal = one('cursor_trust_refusal'), retry = one('cursor_retry_authorized'), ready = one('native_ready');
  const dispatch = one('native_prompt_dispatched'), admit = one('native_prompt_admitted'), settle = one('native_prompt_settled');
  const bind = JSON.stringify(native?.data?.[0]);
  const sameBinding = (e, i) => e && bind != null && JSON.stringify(e.data?.[i]) === bind;
  const ordered = (...events) => events.every((e, i) => e && (i === 0 || service.indexOf(events[i - 1]) < service.indexOf(e)));
  const programName = start => Array.isArray(start?.program?.Windows) ? String.fromCharCode(...start.program.Windows) : '';
  const rightStarts = starts.length === 2 && starts.every((start, i) => start.event === 'owned_process_spawned' && start.trusted === (i === 1)
    && Number.isSafeInteger(start.pid) && start.pid > 0 && programName(start).toLowerCase() === basename(cli.program.path).toLowerCase())
    && starts[0].pid !== starts[1].pid && starts[0].epochMs <= starts[1].epochMs;
  const matchedTrust = ordered(native, refusal, retry, ready) && [refusal, retry].every(e => e.data?.[3] === true && sameBinding(e, 1)
    && typeof e.data[0] === 'string' && realpathSync(e.data[0]) === workspace)
    && refusal.data[2] != null && refusal.data[2] === retry.data[2] && sameBinding(ready, 0);
  const echo = one('submission_echo');
  const matchedTurn = ordered(ready, dispatch, admit, settle) && echo?.data === refusal?.data[2] && dispatch.data?.[1] != null
    && [dispatch, admit, settle].every(e => sameBinding(e, 0) && e.data?.[1] === dispatch.data[1]);
  const calls = mcp?.calls ?? [], init = calls.filter(c => c.method === 'initialize' && c.success && c.server === 'Playwright');
  const tools = calls.filter(c => c.method === 'tools/call');
  const listed = init.length === 1 && init[0].connection != null && calls.find(c => c.method === 'tools/list' && c.success
    && c.tools?.includes('browser_navigate') && c.connection === init[0].connection && c.ordinal > init[0].ordinal);
  const liveMcp = !!listed && tools.length > 0 && tools.every(c => c.success && c.connection === listed.connection && c.ordinal > listed.ordinal);
  require(rightStarts, 'Cursor did not start exactly one untrusted parent and one product-owned trusted parent');
  require(matchedTrust, 'no matched product-owned Cursor trust retry');
  require(matchedTurn, 'missing correlated Cursor dispatch, admission or settlement');
  require(liveMcp, 'missing native Playwright initialize/list and successful calls on one connection');
  const errors = lines(join(events, 'mcp.jsonl')).filter(e => ['blocked_tool','unusable_result','upstream_error','proxy_error','server_spawn_error'].includes(e.event)
    || e.event === 'http_status' && e.data.status >= 400);
  require(!errors.length, 'Cursor Playwright MCP transport or tool error recorded');
  return { starts, events: entries, matchedTrust, matchedTurn, liveMcp, transportErrors: errors.length,
    initialized: calls.filter(c => c.method === 'initialize' && c.success).length,
    listed: calls.filter(c => c.method === 'tools/list' && c.success).length, toolCalls: tools.length };
}

async function desktopCase(dir, row, deps, { rehearsal = false, failedTool = false, deadline, point, cursorPreflight }) {
  const start = performance.now(), paths = folders(dir), { workspace, home, events, scratch } = paths;
  const rec = auditLog(events, 'driver', start), frame = capture(dir, start);
  const result = { requested: route(row), mode: rehearsal ? 'REHEARSAL_LOOPBACK_ONLY' : 'HOSTED', status: 'fail', sends: 0, errors: [] };
  const require = (ok, reason) => { if (!ok && !result.errors.includes(reason)) result.errors.push(reason); };
  const fatal = new Set(['decision', 'error', 'failure', 'native_error', 'native_question', 'private_error', 'native_retry', 'tool_failure']);
  if (cursorPreflight) fatal.add('native_approval_request');
  const eventFailures = () => ['desktop', 'service'].flatMap(source => lines(join(home, `${source}.jsonl`))
    .filter(e => fatal.has(e.event)).map(e => ({ source, ...e })));
  const signal = AbortSignal.any([interrupted.signal, AbortSignal.timeout(Math.max(1, Math.floor(Math.min(msLimit, deadline - start))))]);
  let game, mcp, desk, stopLocal, selected, toolFrame = false, mcpFrame = false;
  const policy = { sends: [result.requested], children: [], sessions: [], commands: [] };
  try {
    if (row.id === cursorId) {
      check(cursorPreflight && !existsSync(cursorPreflight.probeWorkspace) && workspace !== cursorPreflight.probeWorkspace && readdirSync(workspace).length === 0,
        'Cursor requires a new empty hosted workspace distinct from the removed idle probe');
      rec('fresh_workspace_allocated', { workspace, idleProbe: cursorPreflight.probeWorkspace });
    }
    if (!rehearsal) {
      game = await serveGame(workspace, deps);
      mcp = await startMcp({ deps, workspace, output: paths.mcpOutput, origin: game.origin, signal,
        log: auditLog(events, 'mcp', start), retain: (name, png, call) => frame.add('browser', name.replace(/\.png$/, ''), png, call) });
      if (row.agent === 'pi') piMcp(home, mcp.url);
    }
    const env = runtimeEnv(paths, result.requested, mcp, rehearsal ? isolated(home) : undefined);
    if (cursorPreflight) env.EAGENT_CURSOR_EXECUTABLE = cursorPreflight.cli.locator;
    if (rehearsal) stopLocal = await loopback({ kind: failedTool ? 'missing' : 'chat', policy }, env);
    desk = await launchAcceptance({ exe, cwd: paths.driver, env, signal });
    rec('desktop_ready', desk.ready);
    const px = n => Math.round(n * desk.ready.scale);
    const key = key => desk.send({ op: 'key', key });
    const text = text => desk.send({ op: 'text', text });
    const shot = async (label, settleMs = 0) => frame.add('desktop', label, await desk.shot(settleMs));
    const observe = () => desk.send({ op: 'observe' });
    const first = await observe();
    await shot('initial');
    await desk.send({ op: 'click', x: px(point[0]), y: px(point[1]) });
    let prior;
    const wait = async (predicate, timeout = 15000) => {
      const before = performance.now();
      for (;;) {
        signal.throwIfAborted();
        const s = await observe();
        const state = { key: s.key, busy: s.chat?.busy, route: s.chat?.route, selection: s.chat?.selection, permissions: s.chat?.permissions, phase: s.chat?.phase,
          answers: s.chat?.answers.length, tools: s.chat?.tools.length, decision: s.chat?.decision, error: s.error || s.chat?.failure };
        const snapshot = JSON.stringify(state);
        if (snapshot !== prior) rec('view_observed', state);
        prior = snapshot;
        if (result.sends === 0) {
          check(!state.decision && !state.error && !['failed','uncertain'].includes(state.phase), 'Desktop surfaced a decision or failure');
          check(!eventFailures().length, 'transient decision or error recorded');
        } else {
          require(!state.decision && !state.error && !['failed','uncertain'].includes(state.phase), 'Desktop surfaced a decision or failure');
        }
        if (predicate(s)) return s;
        check(performance.now() - before < timeout, 'Desktop transition did not complete');
        await sleep(180, null, { signal });
      }
    };
    selected = await wait(s => s.key !== first.key && s.chat?.connected && s.chat.controller && s.chat.draft != null);
    check(realpathSync(selected.chat.cwd) === workspace && lines(join(home, 'desktop.jsonl')).some(r => r.event === 'folder_picked'), 'explicit workspace selection not observed');
    await shot('workspace-selected', 250);
    const mark = selected.marks.find(([letter, r]) => letter === row.mark && sameRoute(r, result.requested));
    check(mark, 'exact route missing from picker');
    await key('ctrl-l');
    await wait(s => s.models);
    await shot('route-picker', 250);
    await key(row.mark);
    await wait(s => !s.menu && sameRoute(s.chat?.selection, result.requested));
    await text('/permissions');
    await key('enter');
    await wait(s => s.menu && !s.models);
    await shot('permissions-picker', 250);
    await key('down');
    await key('enter');
    await wait(s => !s.menu && s.chat?.permissions?.session === 'full');
    const workspaceFiles = readdirSync(workspace);
    rec('workspace_before_send', { entries: workspaceFiles });
    check(workspaceFiles.length === 0, 'workspace is no longer empty');
    const message = rehearsal ? (failedTool ? 'Read absent.txt and report the result.' : 'Reply only QA_0123456ABCDE. No tools.') : prompt(game.origin);
    await text(message);
    check((await observe()).chat?.draft === message.slice(0,256), 'draft mismatch');
    await shot('full-route-before-send');
    if (cursorPreflight) {
      const before = await wait(() => true);
      check(before.chat?.id === selected.chat.id && before.chat.controller && exactCursor(before.chat.selection) && before.chat.permissions?.session === 'full'
        && realpathSync(before.chat.cwd) === workspace, 'Cursor selection or Full access changed before send');
      check(readdirSync(workspace).length === 0 && !lines(join(home, 'launch.jsonl')).length && !mcp.calls.length
        && lines(join(home, 'desktop.jsonl')).filter(e => e.event === 'folder_picked').length === 1,
        'Cursor folder not fresh or a native parent/MCP connection already opened');
    }
    rec('send', { route: result.requested, promptSha256: hash(message), workspace });
    result.sends++;
    await key('enter'); // Sole application send. No retry, even on ambiguous pipe closure.
    await shot('after-send');
    for (;;) {
      const s = await wait(() => true);
      if (!s.chat.busy && s.chat.answers.length) {
        // Preserve the rendered final even when the settled turn failed QA.
        await shot('final-rendered-markdown', 900).catch(() => require(false, 'final Markdown capture failed'));
        const settled = await wait(() => true);
        result.confirmed = s.chat.route;
        require(s.chat.id === selected.chat.id && sameRoute(s.chat.route, result.requested), 'native route or conversation mismatch');
        require(!settled.chat.busy && settled.chat.answers.length > 0 && settled.chat.id === selected.chat.id && sameRoute(settled.chat.route, result.requested), 'final frame lost settled conversation');
        require(!s.chat.queued && !settled.chat.queued && !s.chat.children && !settled.chat.children, 'unexpected queued or child work');
        require(![...s.chat.tools, ...settled.chat.tools].some(t => t.success === false), 'failed native tool');
        if (rehearsal) require(s.chat.answers[0].trim() === (failedTool ? 'QA_MISSING' : 'QA_0123456ABCDE'), 'wrong loopback receipt');
        break;
      }
      check(!s.chat.decision, 'Desktop requires a decision; no answer was sent');
      check(s.chat.busy || !s.chat.failure && !['failed', 'uncertain'].includes(s.chat.phase), 'Desktop failed without a settled answer');
      if (s.chat.tools.length && !toolFrame) { toolFrame = true; await shot('native-tool-progress'); }
      if (mcp?.calls.some(c => c.method === 'tools/call') && !mcpFrame) { mcpFrame = true; await shot('playwright-tool-activity'); }
      await sleep(220, null, { signal });
    }
    const status = await desk.send({ op: 'status' });
    require(status.hidden && status.pid === desk.ready.pid, 'Desktop lost isolation');
    const admission = lines(join(home, 'admissions.jsonl'));
    require(admission.filter(a => a.kind === 'send' && a.allowed).length === 1 && admission.every(a => a.allowed), 'incorrect application admission budget');
    const service = lines(join(home, 'service.jsonl')), launches = lines(join(home, 'launch.jsonl'));
    require(service.filter(e => e.event === 'submission_echo').length === 1 && service.some(e => e.event === 'native_ready')
      && service.filter(e => e.event === 'native_prompt_dispatched').length === 1
      && service.filter(e => e.event === 'native_prompt_admitted').length === 1
      && service.filter(e => e.event === 'native_prompt_settled').length === 1, 'missing or repeated native admission or settlement proof');
    if (!cursorPreflight) require(launches.length === 1, 'native parent start count mismatch');
    else require(exactCursor(result.confirmed), 'Cursor did not confirm Auto/default with no explicit effort');
    if (!rehearsal) {
      const calls = mcp.calls, good = name => calls.filter(c => c.name === name && c.success);
      const shots = good('browser_take_screenshot').filter(c => c.screenshot);
      require(calls.some(c => c.method === 'initialize' && c.success) && calls.some(c => c.method === 'tools/list' && c.success && c.tools?.includes('browser_navigate')),
        'Playwright not exposed on native connection');
      require(admission.some(a => a.kind === 'e_tool_help'), 'missing coexistence call to e_tool_help');
      require(calls.filter(c => c.method === 'tools/call').every(c => c.success === true) && !calls.some(c => /run_code|evaluate/.test(c.name ?? '')), 'failed, unresolved or disallowed MCP call');
      const input = calls.filter(c => /browser_(click|press_key|mouse_(click|move|down|up)|drag)$/.test(c.name ?? '') && c.success);
      require(good('browser_navigate').some(c => c.navigation), 'missing successful game navigation');
      require(shots.map(c => c.screenshot).join() === '01-before.png,02-built.png,03-reset.png', 'missing or unordered MCP screenshots');
      const between = (a, b) => input.filter(c => c.ordinal > shots[a]?.ordinal && c.ordinal < shots[b]?.ordinal).length;
      require(between(0, 1) >= 2 && between(1, 2) >= 2, 'missing ordered MCP gameplay input');
      const consoleChecks = good('browser_console_messages');
      require(consoleChecks.some(c => c.ordinal < shots[0]?.ordinal && c.consoleErrors === 0)
        && consoleChecks.some(c => c.ordinal > shots[2]?.ordinal && c.consoleErrors === 0)
        && consoleChecks.every(c => c.consoleErrors === 0), 'missing ordered console checks or browser console errors');
      require(readdirSync(paths.browser).filter(f => /^\d\d-0[123]-.*\.png$/.test(f)).length === 3 && toolFrame && mcpFrame, 'missing original MCP or Desktop tool frames');
      require(existsSync(join(workspace, 'index.html')), 'missing game');
      require(existsSync(join(workspace, 'REPORT.md')), 'missing Markdown report');
    }
    result.status = rehearsal ? 'rehearsal-passed' : 'needs-visual-review';
  } catch (e) {
    require(false, signal.aborted ? (interrupted.signal.aborted ? 'supervisor interrupted' : 'hard deadline')
      : e instanceof AuditFailure ? e.message : `driver or subprocess failed (${e.code ?? e.name})`);
    if (desk && !signal.aborted) await desk.shot().then(png => frame.add('desktop', 'failure', png)).catch(() => require(false, 'failure capture unavailable'));
  } finally {
    const cleanup = await Promise.allSettled([desk?.close(), mcp?.close(), game?.close()]);
    result.cleanup = cleanup.every(c => c.status === 'fulfilled');
    cleanup.forEach((c, i) => require(c.status === 'fulfilled', `${['Desktop', 'MCP', 'game server'][i]} shutdown failed`));
    try { stopLocal?.(); } catch { result.cleanup = false; require(false, 'loopback shutdown failed'); }
    try {
      const failures = eventFailures();
      require(!failures.length, 'transient decision or error recorded');
      if (failures.length) save(join(events, 'failures.json'), failures);
    } catch { require(false, 'event failure inventory unavailable'); }
    if (cursorPreflight) {
      try { result.cursor = cursorHostedEvidence(paths, mcp, require, cursorPreflight.cli); }
      catch { require(false, 'could not qualify Cursor trust, native admission or MCP evidence'); }
    }
    for (const log of ['desktop', 'service', 'admissions', 'launch']) {
      try { keepFile(join(home, `${log}.jsonl`), join(events, `${log}.jsonl`)); }
      catch { require(false, `could not retain ${log} log`); }
    }
    try {
      const native = lines(join(home, 'launch.jsonl')).map(e => e.pid);
      result.exitCheck = await waitExited([desk?.ready?.pid, mcp?.pid, ...native]);
      result.cleanup &&= result.exitCheck.remaining.length === 0;
    } catch { result.cleanup = false; }
    try {
      const report = join(workspace, 'REPORT.md'), info = lstatSync(report, { throwIfNoEntry: false });
      if (info) {
        require(info.isFile() && info.size <= 32 * 1024 * 1024, 'Markdown report outside artifact policy');
        if (info.isFile() && info.size <= 32 * 1024 * 1024) keepFile(report, join(dir, 'REPORT.md'));
      }
    } catch { require(false, 'could not retain Markdown report'); }
    try { result.artifacts = copyApp(workspace, join(dir, 'app')); }
    catch (e) { require(false, e instanceof AuditFailure ? e.message : 'could not retain all app artifacts'); }
    await rm(scratch, { recursive: true, force: true, maxRetries: 6 }).catch(() => { result.cleanup = false; require(false, 'scratch cleanup failed'); });
    try { frame.finish(row); } catch { require(false, 'contact sheet failed'); }
    require(result.cleanup, 'owned cleanup unconfirmed');
    if (result.errors.length) {
      result.status = 'fail';
      [result.reason] = result.errors;
      rec('failed', { errors: result.errors });
    }
    result.elapsedMs = Math.round(performance.now() - start);
    save(join(dir, 'result.json'), result);
    writeFileSync(join(dir, 'verdict.md'), `# ${row.id}\n\nMachine: **${result.status}**${result.reason ? ` — ${result.reason}` : ''}.\n\nIndependent visual verdict pending or unreviewable. Inspect [original frame index](frames.md), [machine result](result.json) and [events](events/). Never count a rehearsal image as a hosted capture.\n`);
  }
  return result;
}

function piMcp(home, url) {
  // Use Pi's built-in implementation without loading the daily MCP config or adapter.
  writeFileSync(join(home, 'pi-voxel-mcp.mjs'), `import { createMcpExtension } from '@earendil-works/pi-coding-agent';
export default function(pi) {
  createMcpExtension({ loadConfig: () => ({ servers: [], errors: [] }),
    logPath: ${JSON.stringify(join(home, 'pi-mcp.log'))},
    openUrl: () => { throw Error('OAuth is not available in this QA workspace'); }
  })(pi);
  // An explicit sentinel header disables Pi's automatic MCP OAuth; the proxy drops it.
  pi.registerMcpServer('e_voxel_playwright', { url: ${JSON.stringify(url)}, exposure: 'direct',
    headers: { Authorization: 'Bearer voxel-loopback-only' } });
}
`, { flag: 'wx' });
}
function index(dir, title, results) {
  writeFileSync(join(dir, 'index.md'), [`# ${title}`, '', '| Agent | Status | Reason | Evidence |', '| --- | --- | --- | --- |',
    ...results.map(r => `| ${r.id} | ${r.status} | ${r.reason ?? ''} | [result](${r.id}/result.json) |`)].join('\n') + '\n');
}

async function browserSetup(dir, deps) {
  const workspace = newDir(join(dir, 'browser-setup-only'));
  const output = newDir(join(dir, 'browser-setup-output'));
  writeFileSync(join(workspace, 'index.html'), '<!doctype html><title>QA SETUP ONLY</title><canvas></canvas><script type="module">import * as T from "/vendor/three.module.js"; const r=new T.WebGLRenderer({canvas:document.querySelector("canvas")}); document.body.dataset.webgl=r.getContext().getParameter(7938);</script>');
  const game = await serveGame(workspace, deps), signal = AbortSignal.any([interrupted.signal, AbortSignal.timeout(55_000)]);
  let mcp;
  try {
    mcp = await startMcp({ workspace, output, deps, origin: game.origin, signal, setup: true, log: auditLog(workspace, 'mcp'),
      retain: (_, png) => writeFileSync(join(workspace, 'NOT-HOSTED-MCP-SETUP.png'), png) });
    const observed = await probeMcp(mcp, game.origin, signal);
    check(mcp.calls.some(c => c.screenshot && c.success), 'setup browser screenshot missing');
    save(join(workspace, 'result.json'), observed);
    return observed;
  } finally {
    check((await Promise.allSettled([mcp?.close(), game.close()])).every(c => c.status === 'fulfilled') &&
      (await waitExited([mcp?.pid])).remaining.length === 0, 'official MCP setup cleanup unconfirmed');
  }
}

async function idle(dir, deps, row, candidate, freshCli) {
  const paths = folders(dir), {home, workspace, events, scratch} = paths;
  const rec = auditLog(events, 'preflight'), signal = AbortSignal.any([interrupted.signal, AbortSignal.timeout(65000)]);
  let mcp, game, probePid;
  const result = { id: row.id, status: 'blocked', route: candidate, inference: 'NOT_SENT' };
  try {
    if (freshCli) {
      result.probeWorkspace = workspace;
      result.emptyBeforeProbe = readdirSync(workspace).length === 0;
      check(result.emptyBeforeProbe, 'Cursor disposable idle workspace is not empty');
    }
    game = await serveGame(workspace, deps);
    const log = auditLog(events, 'mcp');
    mcp = await startMcp({ workspace, output: paths.mcpOutput, deps, origin: game.origin, signal,
      log: (event, data) => {
        log(event, data);
        if (row.agent === 'pi' && event === 'result' && data.method === 'tools/list' && data.success && data.tools?.includes('browser_navigate')) {
          writeFileSync(join(home, 'pi-mcp-listed'), 'listed\n');
        }
      }, retain: () => { throw Error('idle native preflight must not take pictures'); } });
    const requested = candidate;
    const env = runtimeEnv(paths, requested, mcp);
    env.EAGENT_VOXEL_IDLE_DIR = home;
    if (freshCli) {
      scopedConfig(env.EAGENT_CONFIG_DIR, ['cursor']);
      env.EAGENT_CURSOR_EXECUTABLE = freshCli.locator;
    }
    if (row.agent === 'pi') piMcp(home, mcp.url);
    const raw = await new Promise((resolve, reject) => {
      const child = execFile(exe, ['--inspect-model'], { env, cwd: workspace, signal, timeout: 60000, maxBuffer: 8 << 20, windowsHide: true },
        (err, stdout) => err ? reject(Error('idle adapter probe failed or timed out')) : resolve(stdout));
      probePid = child.pid;
      child.stdin.on('error', () => {});
      child.stdin.end(JSON.stringify([requested, null, null]));
    });
    const observed = JSON.parse(raw);
    save(join(dir, 'native-idle.json'), observed);
    result.nativeRoute = observed.current ?? null;
    if (row.agent === 'claude') result.applicationTools = observed.applicationTools === true;
    if (row.agent === 'codex') result.playwrightTools = observed.playwrightTools === true;
    result.initialized = mcp.calls.some(c => c.method === 'initialize' && c.success);
    result.listed = mcp.calls.some(c => c.method === 'tools/list' && c.success && c.tools?.includes('browser_navigate'));
    if (existsSync(join(home, 'startup.json'))) result.startup = json(join(home, 'startup.json'));
    if (row.id === cursorId && observed.error === 'workspace trust required') {
      const launches = lines(join(home, 'launch.jsonl'));
      result.refusal = observed.error;
      result.untrustedLaunches = launches.filter(l => l.event === 'owned_process_spawned' && l.trusted === false && Number.isSafeInteger(l.pid) && l.pid > 0).length;
      check(freshCli && exactCursor(requested) && result.untrustedLaunches === 1 && launches.length === 1 && !mcp.calls.length,
        'Cursor idle refusal alone does not qualify; need explicit fresh-trust scope, a single untrusted start and zero idle MCP requests');
      result.status = cursorGate;
      result.reason = 'Only the disposable idle refusal is proven; formal Desktop must prove product auto-trust and native Playwright initialize/list and calls.';
      return result;
    }
    check(!observed.error, observed.error ?? 'idle adapter refused');
    check(row.agent !== 'cursor', 'Cursor idle session did not refuse the disposable workspace; an already trusted context is not fresh trust evidence');
    check(sameRoute({ backend: row.agent, model: observed.current }, requested), 'native idle route did not match exact request');
    check(result.initialized && result.listed, 'native idle MCP initialize and listing not observed');
    if (row.agent === 'pi') result.permissionHook = 'confirmed at native attachment';
    if (row.agent === 'codex') check(result.playwrightTools, 'Codex thread-scoped native MCP inventory did not confirm Playwright tools');
    if (row.agent === 'claude') check(result.applicationTools, 'Claude did not confirm both Playwright and the native application MCP helper');
    result.status = 'ready';
  } catch (e) { result.reason = e.message; }
  finally {
    result.cleanup = (await Promise.allSettled([mcp?.close(), game?.close()])).every(c => c.status === 'fulfilled');
    result.exitCheck = await waitExited([probePid, mcp?.pid, ...lines(join(home, 'launch.jsonl')).map(e => e.pid)]);
    result.cleanup &&= result.reason !== 'cleanup unconfirmed' && result.exitCheck.remaining.length === 0;
    keepFile(join(home, 'launch.jsonl'), join(events, 'launch.jsonl'));
    await rm(scratch, { recursive: true, force: true, maxRetries: 6 }).catch(() => { result.cleanup = false; });
    if (freshCli) result.cleanup &&= !existsSync(scratch);
    if (!result.cleanup) { result.status = 'blocked'; result.reason = 'setup cleanup unconfirmed'; }
    rec('idle_complete', { status: result.status });
    save(join(dir, 'result.json'), result);
  }
  return result;
}

const clean = () => check(!exec('git', ['status', '--porcelain']), 'hosted audit requires a clean checkout');

async function preflight(dir, deps, scope, point, freshTrust, batch, hostedOut, gate) {
  clean();
  const identity = identify(deps);
  const setup = await browserSetup(dir, deps).catch(e => {
    if (e.message === 'official MCP setup cleanup unconfirmed') gate.recordHold();
    throw e;
  });
  const registered = JSON.parse(exec(exe, ['--installed']));
  const config = join(dir, 'discovery-config');
  scopedConfig(config, scope.filter(r => registered[r.agent]?.enabled).map(r => r.agent));
  const env = { ...process.env, EAGENT_CONFIG_DIR: config };
  const cursorCli = freshTrust && registered.cursor?.enabled ? cursorCliEvidence() : null;
  if (freshTrust && !cursorCli) throw new AuditFailure('Cursor is disabled or the native CLI and resolved Windows package cannot be pinned');
  if (cursorCli) env.EAGENT_CURSOR_EXECUTABLE = cursorCli.locator;
  await childExec(process.execPath, [stock, 'discover', '--out', join(dir, 'discovery')], { cwd: repo, env, timeout: 180000, signal: interrupted.signal, windowsHide: true });
  const inventory = json(join(dir, 'discovery', 'inventory.json'));
  const results = [];
  for (const row of scope) {
    const folder = newDir(join(dir, row.id)), agent = inventory.agents[row.agent];
    const cli = agent?.installed && agent.enabled ? (freshTrust ? cursorCli : cliEvidence(row.agent)) : null;
    const model = freshTrust ? detachedAuto(agent) : agent?.models?.find(m => m.provider === row.provider &&
      m.model === row.model && (!row.effort || m.efforts.includes(row.effort)));
    // DSH's mounted directory and Claude's explicitly scoped native readback can
    // supply the exact route even if the detached catalog does not advertise it.
    const candidate = model ? route({ ...row, model: model.model }) : ['dsh', 'claude'].includes(row.agent) ? route(row) : null;
    let reason;
    if (gate.held || interrupted.signal.aborted) reason = 'interruption or preceding cleanup unconfirmed';
    else if (!agent?.installed || !agent?.enabled) reason = 'native agent missing or disabled';
    else if (!candidate) reason = 'exact route or native Auto identity missing from fresh discovery';
    else if (!cli) reason = 'native launcher version not secured';
    const observed = reason ? { status: 'blocked', reason } :
      await gate.drive(batch, row.id, null, () => idle(folder, deps, row, candidate, freshTrust ? cli : null));
    const result = { id: row.id, route: candidate, inference: 'NOT_SENT', ...observed, cli };
    if (freshTrust && result.status === cursorGate &&
        (!cursorPlanRow(result, model, setup) || JSON.stringify(cursorCliEvidence()) !== JSON.stringify(cli))) {
      result.reason = 'fresh trust proof incomplete; inspect detached inventory, idle refusal, cleanup and official MCP setup';
      result.status = 'blocked';
    }
    save(join(folder, 'result.json'), result);
    results.push(result);
    console.log(`${row.id}: ${result.status} ${result.reason ?? ''}`);
  }
  clean();
  check(JSON.stringify(identity) === JSON.stringify(identify(deps)), 'checkout, build, runner or dependencies changed during preflight');
  const plan = { version: planVersion, round: currentRound, batch, hostedOut, historic: gate.historic, identity,
    created: new Date().toISOString(), inventory: inventory.id, limits: limitsFor(scope.length, freshTrust),
    rows: results, point, prompt: hash(prompt('<row-loopback-origin>')), evidence: preflightHashes(dir, results),
    ...(freshTrust ? { cursorPreflight: { detached: detachedAuto(inventory.agents.cursor), officialMcpSetup: setup } } : {}) };
  const digest = planDigest(plan);
  save(join(dir, 'plan.json'), { ...plan, digest });
  index(dir, `Voxel Desktop round ${currentRound} preflight — no inference`, results);
  console.log(`Plan: ${join(dir, 'plan.json')}\nDigest: ${digest}\nBound hosted output: ${hostedOut}`);
  if (results.some(r => !['ready', cursorGate].includes(r.status))) process.exitCode = 1;
}

function preflightHashes(dir, results) {
  const files = ['discovery/inventory.json', 'browser-setup-only/result.json', 'browser-setup-only/mcp.jsonl',
    'browser-setup-only/NOT-HOSTED-MCP-SETUP.png', ...results.flatMap(r => [`${r.id}/result.json`,
      ...(['ready', cursorGate].includes(r.status) ? ['native-idle.json', 'events/launch.jsonl', 'events/preflight.jsonl', 'events/mcp.jsonl'].map(f => `${r.id}/${f}`) : [])])];
  return Object.fromEntries(files.map(file => [file, hashFile(join(dir, file))]));
}

function cursorPlanRow(row, detached, setup) {
  return row.id === cursorId && row.status === cursorGate && exactCursor(row.route) && row.inference === 'NOT_SENT'
    && row.refusal === 'workspace trust required' && row.nativeRoute === null && row.emptyBeforeProbe === true
    && row.initialized === false && row.listed === false && row.untrustedLaunches === 1
    && row.cleanup === true && row.exitCheck?.owned.length === 3 && row.exitCheck.remaining.length === 0
    && typeof row.probeWorkspace === 'string' && isAbsolute(row.probeWorkspace) && !existsSync(row.probeWorkspace)
    && detached?.provider === 'cursor' && detached.name === 'Auto' && detached.model === 'default' && detached.efforts?.length === 0
    && setup?.server?.name === 'Playwright'
    && ['browser_navigate','browser_press_key','browser_click','browser_take_screenshot','browser_console_messages'].every(t => setup.tools?.includes(t));
}

async function run(file, out, only, live, point) {
  check(lstatSync(file).isFile() && basename(file) === 'plan.json', 'use the original preflight plan');
  const { digest, ...plan } = json(file);
  const freshTrust = verifyPlan(plan, digest, live, only, out);
  const deps = plan.identity.deps;
  checkRoot(deps);
  await withRoundGate(parent, `${out} ${digest}`, async gate => {
    clean();
    check(JSON.stringify(gate.historic) === JSON.stringify(plan.historic), 'historical claims changed since preflight');
    check(Date.now() - Date.parse(plan.created) >= 0 && Date.now() - Date.parse(plan.created) < 86_400_000, 'preflight expired');
    check(JSON.stringify(identify(deps)) === JSON.stringify(plan.identity), 'build, revision, runner or pinned dependencies changed');
    const scope = rows.filter(row => only.includes(row.id));
    check(JSON.stringify(plan.limits) === JSON.stringify(limitsFor(scope.length, freshTrust)) &&
      JSON.stringify(plan.point) === JSON.stringify(point) && plan.prompt === hash(prompt('<row-loopback-origin>')), 'limits, folder control or prompt changed');
    check(JSON.stringify(preflightHashes(dirname(file), plan.rows)) === JSON.stringify(plan.evidence), 'preflight evidence changed');
    const dir = newDir(out), deadline = performance.now() + plan.limits.totalMs, results = [];
    save(join(dir, 'run.json'), { round: currentRound, batch: plan.batch, plan: file, digest, identity: plan.identity, limits: plan.limits });
    for (const [i, r] of plan.rows.entries()) {
      const row = scope[i];
      const folder = newDir(join(dir, r.id));
      let observed;
      if (freshTrust ? !cursorPlanRow(r, plan.cursorPreflight?.detached, plan.cursorPreflight?.officialMcpSetup) : r.status !== 'ready')
        observed = { status: 'blocked', reason: r.reason ?? 'missing qualified fresh-trust preflight' };
      else if (r.inference !== 'NOT_SENT' || r.cleanup !== true || !r.route?.model ||
          JSON.stringify(r.route) !== JSON.stringify(route({ ...row, model: row.model ?? 'default' })))
        observed = { status: 'blocked', reason: 'preflight or exact requested route mismatch' };
      else if (interrupted.signal.aborted || performance.now() >= deadline || gate.held)
        observed = { status: 'blocked', reason: 'interruption, deadline or preceding cleanup unconfirmed' };
      else if (!r.cli || JSON.stringify(freshTrust ? cursorCliEvidence() : cliEvidence(row.agent)) !== JSON.stringify(r.cli))
        observed = { status: 'blocked', reason: 'native CLI identity changed' };
      else observed = await gate.drive(plan.batch, r.id, digest, () =>
        desktopCase(folder, { ...row, model: r.route.model.model }, deps, { deadline, point, cursorPreflight: freshTrust ? r : null }));
      if (!existsSync(join(folder, 'result.json'))) save(join(folder, 'result.json'), observed);
      results.push({ id: r.id, ...observed });
      index(dir, `Hosted voxel Desktop audit — round ${currentRound}`, results);
      console.log(`${r.id}: ${observed.status} ${observed.reason ?? ''}`);
    }
    if (results.some(r => r.status !== 'needs-visual-review')) process.exitCode = 1;
  });
}

async function main() {
  const { positionals: [cmd, ...extra], values: o } = parseArgs({ allowPositionals: true, options: {
    ...Object.fromEntries(['out', 'hosted-out', 'deps', 'plan', 'live', 'point', 'only'].map(k => [k, { type: 'string' }])),
    round3: { type: 'boolean' }, 'cursor-fresh-trust': { type: 'boolean' }, 'failed-tool': { type: 'boolean' },
  } });
  if (!cmd || cmd === 'help') {
    console.log('desktop-voxel-accept.mjs <setup|rehearse> --out NEW_DIR [--deps DIR] [--failed-tool for loopback rehearsal]\n' +
      'desktop-voxel-accept.mjs preflight --round3 --only EXACT_BATCH --out NEW_DIR --hosted-out NEW_HOSTED_DIR [--cursor-fresh-trust]\n' +
      'desktop-voxel-accept.mjs run --round3 --only EXACT_BATCH --plan FILE --live DIGEST --out BOUND_HOSTED_DIR\n' +
      'Use 01-pi,02-codex,03-antigravity,04-dsh,05-claude or 06-cursor (requires --cursor-fresh-trust at preflight). Rounds 1 and 2 are spent. Use only an isolated Windows QA environment.');
    return;
  }
  check(!extra.length && ['setup','preflight','run','rehearse'].includes(cmd), 'unknown voxel command or arguments');
  check(process.platform === 'win32' && o.out, 'requires Windows and a fresh private output directory');
  check((cmd === 'preflight' || cmd === 'run') === !!o.round3, 'preflight and run require explicit --round3; rounds 1 and 2 are closed');
  const freshTrust = !!o['cursor-fresh-trust'];
  check(!freshTrust || cmd === 'preflight', '--cursor-fresh-trust is preflight-only');
  check(!o['failed-tool'] || cmd === 'rehearse', '--failed-tool is loopback rehearsal-only');
  const only = o.only?.split(',');
  const out = o.round3 ? roundDirectory(parent, o.out) : resolve(o.out);
  checkRoot(dirname(out));
  const point = (o.point ?? '201,102').split(',').map(Number);
  check(point.length === 2 && point.every(n => Number.isInteger(n) && n >= 0 && n <= 1200), 'invalid GPUI folder button coordinate');
  if (cmd === 'run') {
    check(o.plan && o.live, 'live run requires an authorized plan and digest');
    const file = resolve(o.plan);
    roundDirectory(parent, dirname(file));
    return run(file, out, only, o.live, point);
  }
  const deps = resolve(o.deps ?? join(parent, 'deps')); checkRoot(deps);
  if (cmd === 'preflight') {
    const batch = batchFor(only, freshTrust);
    check(o['hosted-out'], 'preflight requires a bound --hosted-out directory');
    const hostedOut = roundDirectory(parent, o['hosted-out']);
    check(hostedOut.toLowerCase() !== out.toLowerCase() && !existsSync(hostedOut), '--hosted-out must be distinct and not exist');
    return withRoundGate(parent, out, gate => preflight(newDir(out), deps, rows.filter(r => only.includes(r.id)), point, freshTrust, batch, hostedOut, gate));
  }
  const dir = newDir(out);
  if (cmd === 'setup') { identify(deps); await browserSetup(dir, deps); }
  if (cmd === 'rehearse') {
    const row = { ...rows[0], ...offline.pi, agent: 'pi', id: 'REHEARSAL-pi', effort: 'off' };
    const result = await desktopCase(dir, row, deps, { rehearsal: true, failedTool: o['failed-tool'], deadline: performance.now() + 65_000, point });
    console.log(result);
    if (result.status !== 'rehearsal-passed') process.exitCode = 1;
  }
}
main().catch(e => { console.error(e.message); process.exitCode = 1; });
