import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export function save(file, data) {
  writeFileSync(file + '.tmp', JSON.stringify(data, null, 2) + '\n');
  renameSync(file + '.tmp', file);
}

export function report(dir, summary) {
  summary.counts = Object.fromEntries(
    ['pass', 'fail', 'blocked'].map((k) => [k, summary.results.filter((r) => r.status === k).length]),
  );
  summary.counts.unsupported = summary.excluded.filter((r) => r.status === 'unsupported').length;
  save(join(dir, 'summary.json'), summary);
  const lines = [
    `# Desktop acceptance: ${summary.mode}`,
    '',
    `Revision: ${summary.revision}${summary.dirty ? ' (modified)' : ''}`,
    `Machine result: ${summary.status}. Visual review is separate.`,
    '',
    '| Case | Result | Step | Evidence |',
    '| --- | --- | --- | --- |',
  ];
  for (const r of summary.results)
    lines.push(
      `| ${r.id} | ${r.status} | ${r.reason ?? r.step ?? ''} | ${r.image ? `[${r.tiles.length} frames](${r.image})` : 'none'} |`,
    );
  lines.push('', '## Not covered', ...summary.excluded.map((e) => `- ${e.id}: ${e.reason}`));
  writeFileSync(join(dir, 'report.md'), lines.join('\n') + '\n');
}

export function evidence(dir, row, hosted) {
  const frames = [],
    seen = new Set();
  const start = performance.now();
  const step = (name, fields = {}) => {
    row.step = name;
    appendFileSync(
      join(dir, 'events.jsonl'),
      JSON.stringify({ case: row.id, ms: Math.round(performance.now() - start), step: name, ...fields }) + '\n',
    );
  };
  function add(name, png) {
    const hash = createHash('sha256').update(png).digest('hex');
    if (seen.has(hash)) return;
    seen.add(hash);
    if (frames.length === 6) frames.splice(2, 1);
    frames.push({ name, png });
  }
  function finish() {
    row.elapsedMs = Math.round(performance.now() - start);
    row.tiles = frames.map((f) => f.name);
    row.visual = 'unreviewable';
    if (!frames.length) throw Error('no safe screenshot');
    const columns = frames.length > 1 ? 2 : 1;
    const rows = Math.ceil(frames.length / columns);
    // Live frames exclude the sidebar and title bar. Never retain raw intermediate files.
    const filters = [
      hosted ? 'crop=trunc(iw*0.8):trunc(ih*0.86):trunc(iw*0.2):trunc(ih*0.14)' : 'null',
      'scale=960:640:force_original_aspect_ratio=decrease:flags=lanczos',
      'pad=960:678:(ow-iw)/2:38:color=0x253043',
      ...row.tiles.map(
        (name, i) =>
          `drawtext=fontfile=arial.ttf:text='${i + 1}. ${name.replace(/[^a-z0-9 ._-]/gi, ' ')}':x=14:y=7:fontsize=21:fontcolor=white:enable='eq(n,${i})'`,
      ),
      `tile=${columns}x${rows}:nb_frames=${frames.length}:padding=4:color=0x141923`,
    ];
    const png = execFileSync(
      'ffmpeg',
      [
        '-v',
        'error',
        '-f',
        'image2pipe',
        '-c:v',
        'png',
        '-i',
        'pipe:0',
        '-vf',
        filters.join(','),
        '-frames:v',
        '1',
        '-f',
        'image2pipe',
        '-c:v',
        'png',
        'pipe:1',
      ],
      {
        input: Buffer.concat(frames.map((f) => f.png)),
        cwd: join(process.env.WINDIR, 'Fonts'),
        windowsHide: true,
        timeout: 30000,
        maxBuffer: 32 * 1024 * 1024,
        stdio: ['pipe', 'pipe', 'pipe'],
      },
    );
    if (png.length < 24 || png.readUInt32BE(16) !== 964 * columns - 4 || png.readUInt32BE(20) !== 682 * rows - 4)
      throw Error('invalid composite');
    mkdirSync(join(dir, 'screenshots'), { recursive: true });
    row.image = `screenshots/${row.id}.png`;
    row.imageSha256 = createHash('sha256').update(png).digest('hex');
    writeFileSync(join(dir, row.image), png);
    row.visual = 'pending';
  }
  return { step, add, finish };
}
