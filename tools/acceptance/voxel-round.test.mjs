import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { batchFor, planDigest, roundDirectory, verifyPlan, withRoundGate } from './voxel-round.mjs';

const five = ['01-pi', '02-codex', '03-antigravity', '04-dsh', '05-claude'];
const cursor = ['06-cursor'];
const claim = id => `${id}.hosted-attempt`;
const past = '2026-01-01T00:00:00.000Z ' + '1'.repeat(64) + '\n';
const second = '2026-02-01T00:00:00.000Z ' + '2'.repeat(64) + '\n';
const firstDigest = '3'.repeat(64), laterDigest = '4'.repeat(64);
const fakeCase = async () => ({ status: 'fail', cleanup: true });

function audit(t) {
  const parent = mkdtempSync(join(tmpdir(), 'voxel-budget-'));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const ledger = join(parent, 'hosted-claims');
  mkdirSync(join(ledger, 'round2'), { recursive: true });
  mkdirSync(join(parent, 'round2'));
  mkdirSync(join(parent, 'round3'));
  for (const id of [...five, ...cursor]) {
    writeFileSync(join(ledger, claim(id)), past);
    writeFileSync(join(ledger, 'round2', claim(id)), second);
  }
  return { parent, ledger };
}

test('only fresh round 3 plans with an exact batch and bound destination can run', t => {
  const { parent } = audit(t);
  const out = roundDirectory(parent, join(parent, 'round3', 'hosted'));
  const plan = { version: 5, round: 3, batch: batchFor(five, false), rows: five.map(id => ({ id })), hostedOut: out };
  const approved = planDigest(plan);
  assert.equal(verifyPlan(plan, approved, approved, five, out), false);
  assert.throws(() => roundDirectory(parent, join(parent, 'hosted')));
  assert.throws(() => roundDirectory(parent, join(parent, 'round2', 'hosted')));
  for (const [patch, ids, output] of [
    [{ version: 4 }, five, out], [{ round: 1 }, five, out], [{ round: 2 }, five, out], [{ round: 4 }, five, out],
    [{ batch: 'again' }, five, out], [{}, cursor, out], [{}, five.slice(0, 1), out], [{}, five, out + '-copy'],
  ]) {
    const changed = { ...plan, ...patch };
    const digest = planDigest(changed);
    assert.throws(() => verifyPlan(changed, digest, digest, ids, output), /round 3 plan/);
  }
  const cursorPlan = { ...plan, batch: batchFor(cursor, true), rows: cursor.map(id => ({ id })) };
  const fresh = planDigest(cursorPlan);
  assert.equal(verifyPlan(cursorPlan, fresh, fresh, cursor, out), true);
  assert.throws(() => verifyPlan(cursorPlan, fresh, approved, cursor, out), /round 3 plan/);
});

test('both historical ledgers are required and changes invalidate the preflight evidence', async t => {
  const { parent, ledger } = audit(t);
  const snapshot = () => withRoundGate(parent, 'preflight', gate => gate.historic);
  for (const directory of [ledger, join(ledger, 'round2')]) {
    const before = await snapshot();
    const path = join(directory, claim(cursor[0]));
    const original = readFileSync(path);
    rmSync(path);
    await assert.rejects(snapshot(), { code: 'ENOENT' });
    writeFileSync(path, 'invalid');
    await assert.rejects(snapshot(), /invalid historical claim/);
    writeFileSync(path, `2026-03-01T00:00:00.000Z ${firstDigest}\n`);
    assert.notDeepEqual(await snapshot(), before);
    writeFileSync(path, original);
  }
});

test('a failed round 3 case spends one durable row claim across batches and plans; idle spends none', async t => {
  const { parent, ledger } = audit(t);
  const batch = batchFor(five, false), fresh = batchFor(cursor, true);
  let launches = 0;
  const drive = async () => { launches++; return fakeCase(); };
  await withRoundGate(parent, 'preflight', async gate => {
    assert.equal((await gate.drive(batch, five[0], null, fakeCase)).cleanup, true);
    assert.deepEqual(readdirSync(join(ledger, 'round3')), []);
    await assert.rejects(withRoundGate(parent, 'concurrent Cursor', assert.fail), { code: 'EEXIST' });
    await assert.rejects(gate.drive(fresh, five[0], firstDigest, assert.fail), /does not belong/);
    assert.equal((await gate.drive(batch, five[0], firstDigest, drive)).status, 'fail');
  });
  await withRoundGate(parent, 'new plan', async gate => {
    assert.equal((await gate.drive(batch, five[0], laterDigest, drive)).status, 'blocked');
    assert.equal((await gate.drive(batch, five[0], null, assert.fail)).status, 'blocked');
    assert.equal((await gate.drive(fresh, cursor[0], laterDigest, drive)).status, 'fail');
  });
  assert.equal(launches, 2);
  assert.ok(readFileSync(join(ledger, 'round3', claim(five[0])), 'utf8').endsWith(`${firstDigest}\n`));
  assert.ok(readFileSync(join(ledger, 'round3', claim(cursor[0])), 'utf8').endsWith(`${laterDigest}\n`));
  for (const id of [...five, ...cursor]) {
    assert.equal(readFileSync(join(ledger, claim(id)), 'utf8'), past);
    assert.equal(readFileSync(join(ledger, 'round2', claim(id)), 'utf8'), second);
  }
});

test('an exception after a round 3 claim puts the other batch on the original global cleanup hold', async t => {
  const { parent, ledger } = audit(t);
  await assert.rejects(withRoundGate(parent, 'interrupted first batch', gate => gate.drive(batchFor(five, false), five[0], firstDigest, async () => {
    throw Error('lost case cleanup result');
  })), /lost case cleanup/);
  assert.match(readFileSync(join(ledger, 'cleanup-unconfirmed'), 'utf8'), /interrupted first batch/);
  await assert.rejects(withRoundGate(parent, 'Cursor', assert.fail), /global cleanup/);
  assert.ok(readFileSync(join(ledger, 'round3', claim(five[0])), 'utf8').endsWith(`${firstDigest}\n`));
});
