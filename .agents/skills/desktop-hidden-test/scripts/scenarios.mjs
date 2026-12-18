import assert from 'node:assert/strict'
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { launch, preview } from './desktop.mjs'

await mkdir('target', { recursive: true })
const output = await mkdtemp('target/desktop-qa-')
console.log(`Inspect the captures in ${output}`)

// Targets are logical pixels in the default 1200 x 800 fixture layout.
async function capture(name, crop, actions) {
  const desk = await launch({ fixture: `crates/e-desktop/fixtures/${name}.json` })
  try {
    const { pid, width, height, scale } = desk.ready
    const px = n => Math.round(n * scale)
    assert.equal(width, px(1200))
    assert.equal(height, px(800))
    console.log(`${name}: ${width}x${height} at ${scale}x`)
    const commands = actions.map(([op, x, y]) => ({ op, x: px(x), y: px(y) }))
    let index = 0
    for await (const frame of desk.steps(commands)) {
      const image = preview(frame, { crop: crop.map(px), width: crop[2] })
      await writeFile(join(output, `${name}-${index++}.png`), image)
    }
    const status = await desk.send({ op: 'status' })
    assert.equal(status.pid, pid)
    assert.equal(status.hidden, true)
  } finally {
    await desk.close()
  }
}

await capture('preview-privacy', [250, 85, 940, 250], [
  ['click', 920, 190],
  ['click', 370, 179],
  ['click', 370, 199],
])
await capture('sidebar-agents', [15, 210, 210, 200], [
  ['click', 110, 316],
  ['move', 100, 360],
  ['move', 300, 420],
])
