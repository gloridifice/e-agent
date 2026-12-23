// Manual rendered acceptance using the installed Pi CLI and an isolated model endpoint.
import { spawn, execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { isolated, loopback } from './desktop-loopback.mjs';

const [mode, bin = join(process.env.CARGO_TARGET_DIR ?? 'target', 'debug'), language = 'en'] = process.argv.slice(2);
if (!['desktop', 'tui'].includes(mode) || !['en', 'zh-CN'].includes(language)) {
  throw Error('Usage: node tools/acceptance/callback-batches.mjs desktop|tui [matching binary directory] [en|zh-CN]');
}
const root = mkdtempSync(join(tmpdir(), `e-callbacks-${mode}-`));
// Cargo profile markers select development storage before --state-dir is parsed.
const staged = join(root, 'bin');
const exe = name => join(staged, name + (process.platform === 'win32' ? '.exe' : ''));
mkdirSync(staged);
for (const name of ['e', 'e-server', ...(mode === 'desktop' ? ['e-desktop'] : [])]) {
  const source = resolve(bin, name + (process.platform === 'win32' ? '.exe' : ''));
  if (!existsSync(source)) throw Error(`Missing matching executable: ${source}`);
  copyFileSync(source, exe(name));
}
const cwd = join(root, 'workspace');
const state = join(root, 'state');
const env = isolated(root);
env.EAGENT_CONFIG_DIR = join(root, 'config');
mkdirSync(cwd);
mkdirSync(env.EAGENT_CONFIG_DIR);
writeFileSync(join(env.EAGENT_CONFIG_DIR, 'config.toml'), `language = "${language}"
startup_model = { agent = "pi", provider = "acceptance", model = "baseline" }
[agents]
disabled = ["codex", "antigravity", "dsh", "claude", "cursor"]
[permissions]
level = "full"
`);
const groups = [];
const ctx = { kind: 'callback-batches', cwd, record: entry => {
  groups.push({ ...entry, visible: ctx.visibleCallback });
  appendFileSync(join(root, 'groups.jsonl'), JSON.stringify(groups.at(-1)) + '\n');
} };
const stop = await loopback(ctx, env);
const start = async (name, ...args) => {
  const child = spawn(exe(name), ['--state-dir', state, ...args], { cwd, env, stdio: 'inherit' });
  const [status] = await once(child, 'exit');
  if (status !== 0) throw Error(`${name} exited with ${status}`);
};
try {
  const app = mode === 'desktop' ? 'e-desktop' : 'e';
  console.log(`Evidence and disposable profile: ${root}`);
  console.log('Use Pi acceptance/baseline. Send QA_CALLBACK_BATCHES, wait for the silent notice, then send QA_CALLBACK_VISIBLE and wait for its visible reply. Capture both views before exiting the client normally.');
  await start(app, '--cwd', cwd);
  if (ctx.peerError || groups.map(group => `${group.visible}:${group.labels.length}`).join(',') !==
      'false:16,false:4,true:16,true:4' || ctx.expectedLabels?.size !== 0) {
    throw Error('Expected both controlled callback deliveries for the last prompt');
  }
  const sessions = execFileSync(exe('e'), ['--state-dir', state, 'resume'], { cwd, env, encoding: 'utf8' });
  const [id, ...rest] = sessions.trim().split('\n').filter(Boolean).map(line => JSON.parse(line).id);
  if (!id || rest.length) throw Error('Expected exactly one saved conversation');
  console.log(`Reopen ${id} without sending. Inspect both runs, including older rows. Capture replay and exit normally.`);
  ctx.replay = true;
  if (mode === 'desktop') await start(app, '--cwd', cwd);
  else await start(app, 'resume', id);
  if (ctx.peerError) throw Error('Replay unexpectedly started inference');
} finally {
  stop();
  rmSync(staged, { recursive: true, force: true, maxRetries: 5 });
}
