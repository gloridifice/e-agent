import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

// Reuse the native integration peers, including their protocol assertions and synchronization gates.
export async function antigravity(ctx) {
  ctx.env.EAGENT_ANTIGRAVITY_EXECUTABLE = ctx.fixture.executable;
  await ctx.start('antigravity');
  await ctx.submit('Ordinary shared ACP input');
  await ctx.expect('ACP fixture');
  ctx.step('First ACP chunk visible before the prompt response');
  writeFileSync(path.join(ctx.cwd, 'joined'), '');
  await ctx.expect('ACP fixture live progress');
  assert(!ctx.screen().includes('foreign text'), 'Another session appeared in the transcript');
  writeFileSync(path.join(ctx.cwd, 'release'), '');
  await ctx.expect('Fixture background work');
  ctx.step('Background tool visible after the assistant text');
  writeFileSync(path.join(ctx.cwd, 'tool-closed'), '');
}

export async function dsh(ctx) {
  ctx.env.EAGENT_DSH_ACP_EXECUTABLE = ctx.fixture.executable;
  ctx.env.EAGENT_EXPERIMENTAL_DSH_ACP = '1';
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
