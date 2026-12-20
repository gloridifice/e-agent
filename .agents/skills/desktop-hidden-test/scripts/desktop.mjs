import { execFileSync, spawn } from 'node:child_process'
import { readFile, realpath, unlink } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { basename, dirname, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../../../../', import.meta.url))

export function preview(png, { crop, width } = {}) {
  const filters = []
  const w = png.readUInt32BE(16), h = png.readUInt32BE(20)
  if (crop) {
    const [x, y, cw, ch] = crop
    if (crop.length !== 4 || !crop.every(Number.isInteger) || x < 0 || y < 0 ||
        cw <= 0 || ch <= 0 || x + cw > w || y + ch > h) {
      throw new RangeError(`Crop must fit inside ${w}x${h}`)
    }
    filters.push(`crop=${cw}:${ch}:${x}:${y}`)
  }
  if (width !== undefined) {
    if (!Number.isInteger(width) || width <= 0) throw new RangeError('Expected a positive pixel width')
    if (width < (crop?.[2] ?? w)) filters.push(`scale=${width}:-1:flags=lanczos`)
  }
  if (!filters.length) return png
  return execFileSync('ffmpeg', [
    '-v', 'error', '-i', 'pipe:0', '-vf', filters.join(','), '-c:v', 'png', '-f', 'image2pipe', 'pipe:1',
  ], { input: png, windowsHide: true, maxBuffer: 80 * 1024 * 1024, timeout: 15000 })
}

export async function launch({ fixture, exe = 'target/debug/e-desktop.exe', stateDir, cwd, env, signal } = {}) {
  const args = fixture === undefined ? ['--mock'] : ['--fixture', resolve(root, fixture)]
  if (stateDir !== undefined) args.push('--state-dir', resolve(root, stateDir))
  if (cwd !== undefined) args.push('--cwd', resolve(root, cwd))
  return connect(exe, ['--hidden', ...args], root, env, signal)
}

export function launchAcceptance({ exe, cwd, env, signal }) {
  return connect(exe, ['--acceptance'], cwd, env, signal)
}

async function connect(exe, args, cwd, env, signal) {
  const child = spawn(resolve(root, exe), args, {
    cwd, env, signal,
    windowsHide: true,
    stdio: 'pipe',
  })
  let diagnostics = ''
  child.on('error', error => { diagnostics = error.message })
  child.stdin.on('error', error => { diagnostics += error.message })
  child.stderr.setEncoding('utf8').on('data', data => { diagnostics = (diagnostics + data).slice(-4096) })
  const closed = new Promise(done => child.once('close', done))
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity })[Symbol.asyncIterator]()

  async function read() {
    const timer = setTimeout(() => {
      diagnostics += ' Timed out waiting for the hidden desktop.'
      child.kill()
    }, 20000)
    try {
      const { value, done } = await lines.next()
      if (done) throw new Error(diagnostics || 'Hidden desktop exited before replying.')
      const reply = JSON.parse(value)
      if (!reply.ok) throw new Error(reply.error)
      return reply
    } finally {
      clearTimeout(timer)
    }
  }

  async function send(command) {
    if (!child.stdin.writable) throw new Error('The hidden desktop has closed.')
    child.stdin.write(JSON.stringify(command) + '\n')
    return read()
  }

  async function shot(waitMs = 0) {
    if (waitMs) await send({ op: 'wait', ms: waitMs })
    const { path } = await send({ op: 'screenshot' })
    if (!/^e-desktop-[\w-]+\.png$/.test(basename(path)) || await realpath(dirname(path)) !== await realpath(env?.EAGENT_ACCEPTANCE_FRAMES ?? tmpdir())) {
      throw new Error('Unexpected screenshot location.')
    }
    try {
      return await readFile(path)
    } finally {
      await unlink(path)
    }
  }

  async function* steps(commands, waitMs = 350) {
    yield await shot(waitMs)
    for (const command of commands) {
      await send(command)
      yield await shot(waitMs)
    }
  }

  async function close() {
    child.stdin.end()
    const timer = setTimeout(() => child.kill(), 5000)
    const code = await closed
    clearTimeout(timer)
    if (code !== 0) throw new Error(diagnostics || `Hidden desktop exited with code ${code}.`)
  }

  try {
    const ready = await read()
    if (ready.event !== 'ready' || !ready.hidden || ready.pid !== child.pid) {
      throw new Error('Unexpected hidden desktop handshake.')
    }
    return { ready, send, shot, steps, close }
  } catch (error) {
    await close().catch(() => {})
    throw error
  }
}
