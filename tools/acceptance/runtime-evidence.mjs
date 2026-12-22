import { createHash } from 'node:crypto';
import { lstatSync, readFileSync } from 'node:fs';
import { isAbsolute, join, relative, resolve, sep } from 'node:path';
import { admission, cases, contracts } from './runtime-cases.mjs';

export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
export const architecture = { id: 'architecture', adapter: 'shared', mode: 'architecture', contracts: ['A10'],
  description: 'Declared production Cargo dependency boundaries' };
export const scenarios = [architecture, ...cases];
const limit = 8 << 20;

export function artifact(dir, name, max = limit) {
  if (typeof name !== 'string' || !name || isAbsolute(name)) throw Error('Expected a local evidence file');
  const file = resolve(dir, name);
  const path = relative(dir, file);
  if (!path || path.startsWith(`..${sep}`) || path === '..' || isAbsolute(path)) throw Error('Evidence escaped run directory');
  let parent = dir;
  for (const part of path.split(sep)) {
    parent = join(parent, part);
    if (lstatSync(parent).isSymbolicLink()) throw Error('Evidence must not use symlinks');
  }
  const stats = lstatSync(file);
  if (!stats.isFile() || !stats.size || stats.size > max) throw Error('Missing or oversized evidence');
  return readFileSync(file);
}

export const json = (dir, name) => JSON.parse(artifact(dir, name));

export function visual(dir, result, id) {
  try {
    const image = artifact(dir, result.image, 32 << 20);
    if (!image.subarray(0, 8).equals(Buffer.from('89504e470d0a1a0a', 'hex')) || sha256(image) !== result.imageSha256)
      throw Error('Composite missing or changed');
    const review = json(dir, 'review.json')[id];
    if (review?.status === 'issue') return { status: 'fail', reason: 'Reviewer identified a visual issue' };
    const count = result.tiles?.length;
    if (review?.status !== 'accepted' || !count || !Array.isArray(review.tiles) || review.tiles.length !== count ||
        !Array.from({ length: count }, (_, i) => i + 1).every(tile => review.tiles.includes(tile)) ||
        typeof review.note !== 'string' || !review.note.trim() || review.note.length > 1000)
      return { status: 'unavailable', reason: 'Independent review of every tile is required' };
    return { status: 'pass' };
  } catch {
    return { status: 'unavailable', reason: 'No matching composite and independent review' };
  }
}

export function sameBuild(a, b) {
  return a.revision === b.revision && a.dirty === false && b.dirty === false && a.platform === b.platform && a.arch === b.arch;
}

export function verify(summary, scenario, run, row, dir) {
  if (row.status !== 'pass') return row.status === 'fail' ? { status: 'fail', reason: row.reason } :
    { status: 'unavailable', reason: row.reason };
  try {
    if (scenario.mode === 'native' || (scenario.mode === 'rendered' && scenario.desktopMode === 'offline')) {
      if (typeof row.version !== 'string' || !/^\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?$/.test(row.version))
        return { status: 'unavailable', reason: 'Exact installed CLI version was not observed' };
    }
    if (scenario.terminal || scenario.desktop) {
      if (summary.revision !== run.revision || summary.dirty !== false)
        return { status: 'unavailable', reason: 'Runner evidence is stale or dirty' };
      if (scenario.desktop) {
        const match = summary.results.find(r => r.id === scenario.desktop);
        if (summary.mode !== scenario.desktopMode || match?.status !== 'pass') throw Error('Wrong Desktop outcome');
        return visual(dir, match, scenario.desktop);
      }
      const match = summary.results.find(r => r.name === scenario.terminal);
      if (summary.platform !== run.platform || match?.kind !== 'native-pty-loopback' || match.status !== 'pass')
        throw Error('Wrong terminal evidence kind or outcome');
      artifact(dir, 'events.jsonl');
    } else {
      if (scenario.id === 'architecture') {
        if (summary.ok !== true || summary.issues?.length !== 0) throw Error('Production graph failed');
      } else {
        artifact(dir, row.log);
        if (summary.status !== 0 || summary.case !== scenario.id || summary.kind !== scenario.mode || summary.log !== row.log ||
            sha256(artifact(dir, row.log)) !== summary.logSha256) throw Error('Missing matching successful invocation');
      }
    }
    return { status: 'pass', version: row.version };
  } catch {
    return { status: 'unavailable', reason: 'Missing or inconsistent runner evidence' };
  }
}

const lane = ({ adapter, contract, layer }) => `${adapter}/${contract}/${layer}`;

function independentReviews({ dir, build, packet }) {
  const text = value => typeof value === 'string' && value.trim().length > 0;
  if (!sameBuild(build, packet) || !text(packet.reviewer) || !Array.isArray(packet.reviews))
    throw Error('Expected independent evidence for this clean revision and platform');
  const known = new Set(admission.map(lane));
  const reviews = new Map();
  for (const row of packet.reviews) {
    const id = lane(row);
    if (!known.has(id) || reviews.has(id) || !['pass', 'fail'].includes(row.status) ||
        ![row.route, row.version, row.observed, row.negative].every(text) ||
        sha256(artifact(dir, row.file, 32 << 20)) !== row.sha256)
      throw Error(`Invalid or duplicate review evidence: ${id}`);
    reviews.set(id, { ...row, reviewer: packet.reviewer });
  }
  return reviews;
}

export function matrix(outcomes, supplement) {
  const reviews = supplement ? independentReviews(supplement) : new Map();
  // Unimplemented drivers mark manual coverage needs; they are not runnable checks.
  const automated = scenarios.filter(s => !s.unavailable);
  const checks = new Set(automated.map(s => s.id));
  const rows = admission.map(({ requires, missing, ...row }) => {
    const review = reviews.get(lane(row));
    const results = requires.filter(id => checks.has(id)).map(id => outcomes.get(id)?.status ?? 'unavailable');
    const status = results.includes('fail') || review?.status === 'fail' ? 'fail'
      : review?.status === 'pass' && results.every(value => value === 'pass') ? 'pass' : 'unavailable';
    return { ...row, title: contracts[row.contract], status, requires, review,
      ...(!review && { reason: missing }) };
  });
  const requiredChecks = automated.map(s => ({ id: s.id, status: outcomes.get(s.id)?.status ?? 'unavailable' }));
  const replay = outcomes.get('dsh-read-replay');
  const native = outcomes.get('dsh-tools');
  const paired = replay?.status === 'pass' && native?.status === 'pass' && replay.version && replay.version === native.version;
  const comparisons = [{ adapter: 'dsh', contract: 'A19', scope: 'other-kind read',
    captureVersion: replay?.version ?? null, nativeVersion: native?.version ?? null,
    status: replay?.status === 'fail' || native?.status === 'fail' ? 'fail' : paired ? 'pass' : 'unavailable',
    ...(!paired && { reason: 'Need passing replay and installed CLI evidence for the same exact version' }),
  }];
  return { rows, requiredChecks, comparisons, certified: rows.every(row => row.status === 'pass') &&
    requiredChecks.every(row => row.status === 'pass') && comparisons.every(row => row.status === 'pass') };
}