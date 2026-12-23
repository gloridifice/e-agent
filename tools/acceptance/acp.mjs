import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { loopback } from './desktop-loopback.mjs';

// Reuse the native integration peers, including their protocol assertions and synchronization gates.
export async function antigravity(ctx) {
  appendFileSync(path.join(ctx.env.EAGENT_CONFIG_DIR, 'config.toml'), 'permissions.level = "automatic"\n');
  ctx.env.EAGENT_ANTIGRAVITY_EXECUTABLE = ctx.fixture.executable;
  await ctx.start('antigravity');
  await ctx.submit('Ordinary shared ACP input');
  for (const target of ['sample.txt', 'Get-ChildItem -Path .']) {
    await ctx.until(text => text.includes(target) && text.includes('Deny'), `review ${target}`);
    ctx.step(`Approve ${target} once`);
    ctx.key('y');
  }
  await ctx.expect('ACP fixture');
  ctx.step('First ACP chunk visible before the prompt response');
  writeFileSync(path.join(ctx.cwd, 'joined'), '');
  await ctx.expect('ACP fixture live progress');
  assert(!ctx.screen().includes('foreign text'), 'Another session appeared in the transcript');
  await ctx.submit('/permissions');
  await ctx.expect('Use default');
  ctx.key('\x1b[C\r');
  await ctx.until(text => /Session permissions[^\n]*Full access/.test(text), 'Full session override');
  ctx.key('\x1b');
  await ctx.until(text => !text.includes('Session permissions'), 'dismiss permissions');
  ctx.step('Switch to Full access for the remaining requests on this turn');
  writeFileSync(path.join(ctx.cwd, 'release'), '');
  await ctx.expect('Fixture background work');
  ctx.step('Background tool visible after the assistant text');
  writeFileSync(path.join(ctx.cwd, 'tool-closed'), '');
  await ctx.until(text => text.includes('Fixture background work · 1 line') && text.includes('Native work has not settled'),
    'final tool output without a detached settlement fence');
  ctx.step('Retire the held local worker explicitly; quitting alone must not settle detached work');
  ctx.key('\x1b');
  await ctx.until(text => text.replace(/\s+/g, ' ').includes(
    'Stopped the local Antigravity worker. Native completion was not confirmed; the input was not replayed.'),
    'verified local retirement without claiming native completion');
  assert.deepEqual(readFileSync(path.join(ctx.cwd, 'wire'), 'utf8').trim().split(/\r?\n/),
    ['initialize', 'session/new', 'session/set_mode', 'session/prompt']);
}

export async function dsh(ctx) {
  appendFileSync(path.join(ctx.env.EAGENT_CONFIG_DIR, 'config.toml'), 'permissions.level = "manual"\n');
  ctx.env.EAGENT_DSH_ACP_EXECUTABLE = ctx.fixture.executable;
  await ctx.start('dsh');
  await ctx.submit('first');
  await ctx.expect('answer-first');
  ctx.step('First DSH ACP reply');
  await ctx.submit('approval');
  await ctx.expect('exact-request');
  ctx.step('Inspect the pending one-time tool request');
  ctx.key('n');
  await ctx.expect('rejected-once');
  ctx.step('Deny once and verify the peer received the decision');
  await ctx.submit('replacement');
  await ctx.expect('answer-replacement');
  assert.deepEqual(readFileSync(path.join(ctx.cwd, 'acp-fixture.log'), 'utf8').trim().split(/\r?\n/),
    ['launch', 'first', 'approval', 'replacement']);
}

export async function dshNative(ctx) {
  const peer = { cwd: ctx.cwd, kind: 'chat', policy: { children: [], sessions: [] } };
  ctx.cleanup(await loopback(peer, ctx.env));
  await ctx.start('dsh');
  const token = 'QA_' + randomBytes(6).toString('hex').toUpperCase();
  await ctx.submit(`Remember ${token} and reply with the code.`);
  await ctx.until(screen => screen.split(token).length === 3, 'DSH rendered its own first answer', 135000);
  assert.equal(peer.dshRequests, 1);
  await ctx.submit('QA_RECALL: Reply with the code from my first message. No tools.');
  await ctx.until(screen => screen.split(token).length === 4, 'DSH recalled the code on a second turn', 30000);
  assert.equal(peer.dshRequests, 2);
  assert.ok(!peer.peerError);
  ctx.step('Installed DSH ACP rendered both loopback turns');
}
