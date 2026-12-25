import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

export async function companion(t, suffix = '') {
  const directory = await mkdtemp(join(tmpdir(), 'e-pi-companion-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const source = new URL('../../adapters/e-adapter-pi/src/', import.meta.url);
  const subagents = await readFile(new URL('subagents.mjs', source), 'utf8');
  await writeFile(join(directory, 'pie-subagents.mjs'), subagents.replace('__PIE_DISPATCH_TAG__', ''));
  await copyFile(new URL('steering_companion.mjs', source), join(directory, 'pie-steering-companion.mjs'));
  return import(`${pathToFileURL(join(directory, 'pie-subagents.mjs'))}?${suffix}`);
}
