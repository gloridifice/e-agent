import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import pty from 'node-pty';
import xterm from '@xterm/headless';

const windows = process.platform === 'win32';
const exe = name => windows ? `${name}.exe` : name;

// Own the service process explicitly: the normal auto-launched sibling can outlive e.
export async function terminate(child) {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  const closed = once(child, 'close');
  if (windows) {
    try {
      execFileSync('taskkill.exe', ['/pid', String(child.pid), '/t', '/f'], { stdio: 'ignore', timeout: 5000 });
    } catch { child.kill(); }
  } else {
    try { process.kill(-child.pid, 'SIGKILL'); } catch { child.kill('SIGKILL'); }
  }
  await Promise.race([closed, delay(5000, null, { ref: false }).then(() => { throw Error('Process did not exit'); })]);
}

function environment(home) {
  const env = {};
  for (const key of ['PATH', 'SystemRoot', 'PATHEXT', 'COMSPEC', 'WINDIR', 'SystemDrive']) {
    if (process.env[key]) env[key] = process.env[key];
  }
  return Object.assign(env, {
    HOME: home, USERPROFILE: home,
    APPDATA: windows ? path.join(home, 'AppData', 'Roaming') : home,
    LOCALAPPDATA: windows ? path.join(home, 'AppData', 'Local') : home,
    TMP: home, TEMP: home, TMPDIR: home, XDG_CONFIG_HOME: home, XDG_CACHE_HOME: home,
    EAGENT_CONFIG_DIR: path.join(home, 'config'), CODEX_HOME: path.join(home, '.codex'),
    PI_CODING_AGENT_DIR: path.join(home, 'pi'), PI_OFFLINE: '1', DSH_HOME: path.join(home, '.dsh'),
    GIT_CONFIG_NOSYSTEM: '1', TERM: 'xterm-256color', LANG: 'en_US.UTF-8',
  });
}

export async function terminalCase({ bin, log, signal, fixture }, scenario) {
  if (process.platform === 'darwin') {
    // npm can unpack node-pty's prebuilt spawn-helper without its execute bit.
    const helper = path.resolve(import.meta.dirname, `../node_modules/node-pty/prebuilds/darwin-${process.arch}/spawn-helper`);
    const info = lstatSync(helper, { throwIfNoEntry: false });
    if (info?.isFile() && !(info.mode & 0o100)) chmodSync(helper, info.mode | 0o100);
  }
  const home = mkdtempSync(path.join(os.tmpdir(), 'e-pty-'));
  const cwd = path.join(home, fixture?.workspace ?? 'workspace');
  const state = path.join(home, 'state');
  const env = environment(home);
  const cleanup = [];
  const terminal = new xterm.Terminal({ cols: 120, rows: 36, scrollback: 0, allowProposedApi: true });
  let proc, server, exited, serviceError;
  let serverDiagnostic = '';
  function screen() {
    const buffer = terminal.buffer.active;
    return Array.from({ length: terminal.rows }, (_, i) => buffer.getLine(i)?.translateToString(true) ?? '').join('\n').trimEnd();
  }
  async function until(predicate, description, timeout = 15000) {
    const deadline = performance.now() + timeout;
    do {
      signal.throwIfAborted();
      if (serviceError) throw serviceError;
      if (server?.exitCode != null || server?.signalCode) throw Error(`e-server exited (${server.exitCode ?? server.signalCode})${serverDiagnostic.trim() ? `: ${serverDiagnostic.trim()}` : ''}`);
      if (exited) throw Error(`e exited (${exited.exitCode}) during ${description}`);
      if (predicate(screen())) return;
      await delay(40, undefined, { signal });
    } while (performance.now() < deadline);
    throw Error(`Timed out: ${description}`);
  }
  async function start(agent) {
    if (server) throw Error('Each scenario owns one service');
    for (const other of ['pi', 'codex', 'antigravity']) {
      if (agent !== other) env[`EAGENT_${other.toUpperCase()}_EXECUTABLE`] = path.join(home, 'disabled', exe(other));
    }
    // Match installed startup without consulting Cargo's per-user development root.
    for (const name of ['e', 'e-server']) copyFileSync(path.join(bin, exe(name)), path.join(home, exe(name)));
    const args = ['--state-dir', state];
    server = spawn(path.join(home, exe('e-server')), args, { env, cwd, windowsHide: true, detached: !windows, stdio: ['ignore', 'ignore', 'pipe'] });
    server.stderr.setEncoding('utf8');
    server.stderr.on('data', chunk => { serverDiagnostic = (serverDiagnostic + chunk).slice(-2048); });
    server.on('error', error => { serviceError = error; });
    cleanup.push(async () => {
      if (!windows && server.exitCode === null && server.signalCode === null) {
        const closed = once(server, 'close');
        server.kill('SIGTERM');
        await Promise.race([closed, delay(6000, null, { ref: false })]);
      }
      await terminate(server);
    });
    await until(() => existsSync(path.join(state, '.e-session-server.lock')), 'service startup');
    proc = pty.spawn(path.join(home, exe('e')), [...args, '--agent', agent], {
      env, cwd, cols: terminal.cols, rows: terminal.rows, name: env.TERM,
    });
    terminal.onData(response => proc.write(response));
    proc.onData(data => terminal.write(data));
    const exit = new Promise(resolve => proc.onExit(event => { exited = event; resolve(); }));
    cleanup.push(async () => {
      if (!exited) {
        proc.write('\x11'); // Quit the current conversation.
        await Promise.race([exit, delay(1200, null, { ref: false })]);
      }
      if (!exited && windows) {
        try { process.kill(proc.pid); } catch (error) { if (error.code !== 'ESRCH') throw error; }
      } else if (!exited) proc.kill();
      await Promise.race([exit, delay(5000, null, { ref: false }).then(() => { throw Error('PTY did not exit'); })]);
    });
    await until(text => text.includes(`e·${agent}`), `${agent} first frame`);
    let previous = screen();
    log('ready', { agent, pid: proc.pid, serverPid: server.pid }, previous);
    const capture = setInterval(() => {
      const current = screen();
      if (current !== previous) {
        previous = current;
        log('frame', {}, current);
      }
    }, 350);
    cleanup.push(() => clearInterval(capture));
  }
  const ctx = {
    home, cwd, env, start, screen, until, fixture, cleanup: fn => cleanup.push(fn),
    step: description => log('step', { description }, screen()),
    expect: (text, timeout) => until(view => view.includes(text), `screen contains ${text}`, timeout),
    key: sequence => proc.write(sequence),
    submit: text => proc.write(`${text}\r`),
  };
  try {
    mkdirSync(cwd);
    // Windows known-folder lookup verifies these directories in the isolated profile.
    if (windows) {
      mkdirSync(env.APPDATA, { recursive: true });
      mkdirSync(env.LOCALAPPDATA, { recursive: true });
    }
    mkdirSync(env.EAGENT_CONFIG_DIR);
    writeFileSync(path.join(env.EAGENT_CONFIG_DIR, 'config.toml'), 'language = "en"\nshow_tips = false\n');
    await scenario(ctx);
    await until(() => true, 'final frame');
    log('verified', {}, screen());
  } catch (error) {
    log('failure-frame', {}, screen());
    throw error;
  } finally {
    const errors = [];
    for (const fn of cleanup.reverse()) {
      try { await fn(); } catch (error) { errors.push(error.message); }
    }
    terminal.dispose();
    await rm(home, { recursive: true, force: true, maxRetries: 6, retryDelay: 200 });
    if (errors.length) throw Error(`Cleanup: ${errors.join('; ')}`);
  }
}
