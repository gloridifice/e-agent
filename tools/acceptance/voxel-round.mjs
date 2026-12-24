import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { basename, dirname, join, resolve } from 'node:path';

const batches = {
  '01-05': ['01-pi', '02-codex', '03-antigravity', '04-dsh', '05-claude'],
  '06-fresh-trust': ['06-cursor'],
};
export const currentRound = 3;
export const planVersion = 5;
const name = id => `${id}.hosted-attempt`;
export const hash = bytes => createHash('sha256').update(bytes).digest('hex');
export const planDigest = plan => hash(JSON.stringify(plan));

export function batchFor(ids, freshTrust) {
  const batch = freshTrust ? '06-fresh-trust' : '01-05';
  if (ids?.join() !== batches[batch].join()) throw Error('requires exact batch 01–05 or 06-cursor with fresh trust');
  return batch;
}

function realDir(dir) {
  if (!lstatSync(dir).isDirectory()) throw Error(`expected a real audit directory: ${dir}`);
  return realpathSync(dir);
}

export function roundDirectory(parent, path) {
  const root = realDir(join(realDir(parent), `round${currentRound}`));
  const dir = resolve(path);
  if (realDir(dirname(dir)) !== root) throw Error('evidence must be in a direct child of the current private round directory');
  if (existsSync(dir) && realDir(dir) !== join(root, basename(dir))) throw Error('evidence directory must not be an alias');
  return join(root, basename(dir));
}

export function verifyPlan(plan, digest, suppliedDigest, ids, out) {
  const batch = batchFor(plan.rows?.map(r => r.id), plan.batch === '06-fresh-trust');
  if (plan.version !== planVersion || plan.round !== currentRound || plan.batch !== batch || !suppliedDigest ||
      digest !== suppliedDigest || digest !== planDigest(plan) || ids?.join() !== batches[batch].join() || plan.hostedOut !== out)
    throw Error('round 3 plan, digest, exact batch or bound evidence directory changed');
  return batch === '06-fresh-trust';
}

function historicClaims(directory) {
  const root = realDir(directory);
  return Object.fromEntries(Object.values(batches).flat().map(id => {
    const file = join(root, name(id));
    if (!lstatSync(file).isFile()) throw Error(`historical claim is not a regular file: ${id}`);
    const contents = readFileSync(file);
    if (!/^\S+ [a-f0-9]{64}\r?\n$/.test(contents.toString())) throw Error(`invalid historical claim: ${id}`);
    return [id, hash(contents)];
  }));
}

export async function withRoundGate(parent, owner, action) {
  const ledger = realDir(join(realDir(parent), 'hosted-claims'));
  const lock = join(ledger, 'active-run'), hold = join(ledger, 'cleanup-unconfirmed');
  writeFileSync(lock, `${owner}\n`, { flag: 'wx' });
  let keepLock = false;
  try {
    if (lstatSync(hold, { throwIfNoEntry: false })) throw Error('global cleanup is still unconfirmed');
    const historic = { round1: historicClaims(ledger), round2: historicClaims(join(ledger, 'round2')) };
    const round = join(ledger, `round${currentRound}`);
    if (!existsSync(round)) mkdirSync(round);
    realDir(round);
    let held = false;
    const checkId = (batch, id) => {
      if (!batches[batch]?.includes(id)) throw Error('row does not belong to this batch');
    };
    const recordHold = () => {
      held = true;
      keepLock = true;
      writeFileSync(hold, `${owner}\n`, { flag: 'wx' });
      keepLock = false;
    };
    // All native work passes through this boundary: an unknown result must not
    // release the global lock for the next batch without first writing the hold.
    const drive = async (batch, id, digest, run) => {
      checkId(batch, id);
      if (held) throw Error('global cleanup is still unconfirmed');
      if (digest != null && !/^[a-f0-9]{64}$/.test(digest)) throw Error('invalid claim digest');
      const file = join(round, name(id));
      if (lstatSync(file, { throwIfNoEntry: false })) return { status: 'blocked', reason: 'round 3 attempt already claimed' };
      if (digest != null) writeFileSync(file, `${new Date().toISOString()} ${digest}\n`, { flag: 'wx' });
      let result;
      try { result = await run(); }
      catch (e) { recordHold(); throw e; }
      if (result.cleanup !== true) recordHold();
      return result;
    };
    return await action({ historic, drive, recordHold, get held() { return held; } });
  } finally { if (!keepLock) await rm(lock); }
}
