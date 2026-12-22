import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';
import { adapters } from './desktop-plan.mjs';
import { matrix, scenarios, sha256, verify } from './runtime-evidence.mjs';
import { checkRuntimeGraph } from './runtime-graph.mjs';

function graphFixture() {
  const workspace = resolve('synthetic-workspace');
  const packages = [];
  function add(name, links = []) {
    const dir = pathTo(name);
    const pkg = { name, id: name, manifest_path: join(dir, 'Cargo.toml'), dependencies: links.map(dep => edge(dep)) };
    packages.push(pkg);
    return pkg;
  }
  const pathTo = name => join(workspace, name);
  const edge = (name, extra) => ({ name, kind: null, optional: false, target: null, path: pathTo(name), ...extra });
  add('e-runtime');
  const kernel = add('e-agent-kernel', ['e-runtime']);
  const sdk = add('e-agent-adapter', ['e-runtime']);
  add('e-agent-acp', ['e-agent-adapter']);
  const providers = adapters.map(name => add(`e-adapter-${name}`));
  add('e-server', ['e-runtime', kernel.name, ...providers.map(p => p.name)]);
  return { add, edge, sdk, kernel, providers,
    check: () => checkRuntimeGraph({ workspace_members: packages.map(p => p.id), packages }) };
}

test('the production graph rejects dormant, renamed and transitive reverse edges, not dev dependencies', () => {
  const { check, add, edge, sdk, kernel, providers } = graphFixture();
  const [from, peer] = providers;
  from.dependencies.push(edge(peer.name, { kind: 'dev' }));
  assert.equal(check().ok, true);

  add('e-desktop');
  add('headless-helper', ['e-desktop']);
  sdk.dependencies.push(edge('headless-helper'));
  kernel.dependencies.push(edge('e-agent-adapter', { kind: 'build' }));
  from.dependencies.push(edge(peer.name, { rename: 'harmless', optional: true, target: 'cfg(target_os = "windows")' }));
  const { ok, issues } = check();
  assert.equal(ok, false);
  assert(issues.some(issue => issue.includes('e-agent-adapter -> headless-helper -> e-desktop')));
  assert(issues.some(issue => issue.includes('e-agent-kernel -> e-agent-adapter')));
  assert(issues.some(issue => issue.includes(`${from.name} -> ${peer.name}`)));
});

test('nominal fixture and replay successes do not qualify missing native work', () => {
  const outcomes = new Map(scenarios.filter(s => !['native', 'rendered'].includes(s.mode)).map(s => [s.id, { status: 'pass' }]));
  outcomes.set('dsh-read-replay', { status: 'pass', version: '0.2.2-rc.5' });
  assert.equal(matrix(outcomes).certified, false);
  assert.equal(matrix(outcomes).comparisons[0].status, 'unavailable');
  outcomes.set('dsh-tools', { status: 'pass', version: '0.2.3' });
  assert.equal(matrix(outcomes).comparisons[0].status, 'unavailable');
  outcomes.set('dsh-tools', { status: 'pass', version: '0.2.2-rc.5' });
  const result = matrix(outcomes);
  assert.equal(result.comparisons[0].status, 'pass');
  assert.equal(result.rows.find(row => row.adapter === 'dsh' && row.contract === 'A19' && row.layer === 'native').status, 'unavailable');
  assert.equal(result.rows.find(row => row.contract === 'A20').status, 'unavailable');
  outcomes.set('tools-dsh', { status: 'fail' });
  assert.equal(matrix(outcomes).rows.find(row => row.adapter === 'dsh' && row.contract === 'A17' && row.layer === 'desktop').status, 'fail');
});

test('Desktop machine success cannot satisfy visual review or substitute fixture evidence for native', t => {
  const dir = mkdtempSync(join(tmpdir(), 'runtime-gate-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const scenario = scenarios.find(s => s.id === 'chat-pi');
  const run = { revision: 'candidate', dirty: false, platform: 'win32', arch: 'x64' };
  const image = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aWXYAAAAASUVORK5CYII=', 'base64');
  writeFileSync(join(dir, 'chat.png'), image);
  const machine = { ...run, mode: 'offline', results: [{ id: 'chat-pi', status: 'pass', image: 'chat.png', imageSha256: sha256(image), tiles: ['Before', 'After'] }] };
  const row = { status: 'pass', version: '1.2.3' };
  const check = (summary = machine) => verify(summary, scenario, run, row, dir).status;
  const review = (status, tiles) => writeFileSync(join(dir, 'review.json'), JSON.stringify({ 'chat-pi': { status, tiles, note: 'Answer and restored chat visible' } }));
  assert.equal(check(), 'unavailable');
  review('accepted', [1]);
  assert.equal(check(), 'unavailable');
  review('issue', [1, 2]);
  assert.equal(check(), 'fail');
  review('accepted', [1, 2]);
  assert.equal(check(), 'pass');
  assert.equal(check({ ...machine, mode: 'fixture' }), 'unavailable');
  assert.equal(check({ ...machine, revision: 'old' }), 'unavailable');
  writeFileSync(join(dir, 'chat.png'), Buffer.concat([image, Buffer.from('changed')]));
  assert.equal(check(), 'unavailable');
});
