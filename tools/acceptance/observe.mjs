#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs } from 'node:util';

const { values, positionals } = parseArgs({ allowPositionals: true, options: {
  module: { type: 'string' }, follow: { type: 'boolean' }, frames: { type: 'boolean' },
} });
if (positionals.length !== 1) {
  throw Error('node tools/acceptance/observe.mjs <run-directory> [--module pi-route] [--follow] [--frames]');
}
const dir = path.resolve(positionals[0]);
let next = 0;
let lastEvent = Date.now();
for (;;) {
  const lines = readFileSync(path.join(dir, 'events.jsonl'), 'utf8').split('\n');
  // Ignore a partial final line while the runner is appending.
  for (; next < lines.length - 1; next++) {
    const event = JSON.parse(lines[next]);
    lastEvent = Date.now();
    if (event.module === 'run' && event.event === 'start' && values.module &&
        !event.selected.includes(values.module) && !(event.build && values.module === 'build')) {
      throw Error(`Module not selected: ${values.module}`);
    }
    if (values.module && event.module !== values.module && event.module !== 'run') continue;
    if (!values.frames && event.event === 'frame') continue;
    if (event.frame) {
      if (!/^\d+-[a-z0-9-]+\.txt$/.test(event.frame)) throw Error('Invalid frame name');
      event.screen = readFileSync(path.join(dir, event.frame), 'utf8');
    }
    console.log(JSON.stringify(event));
    if (event.module === 'run' && event.event === 'end') process.exitCode = event.ok ? 0 : 1;
  }
  if (!values.follow || process.exitCode !== undefined) break;
  if (Date.now() - lastEvent > 660_000) throw Error('No progress reported by runner');
  await delay(200);
}
