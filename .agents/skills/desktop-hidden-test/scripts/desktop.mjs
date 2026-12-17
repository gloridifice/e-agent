import { spawn } from 'node:child_process'
import { readFile, realpath, unlink } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { basename, dirname, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../../../../', import.meta.url))

export async function launch({ fixture, exe = 'target/debug/e-desktop.exe' } = {}) {
  const source = fixture === undefined ? ['--mock'] : ['--fixture', resolve(root, fixture)]
  const child = spawn(resolve(root, exe), ['--hidden', ...source], {
    cwd: root,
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
    if (!/^e-desktop-[\w-]+\.png$/.test(basename(path)) || await realpath(dirname(path)) !== await realpath(tmpdir())) {
      throw new Error('Unexpected screenshot location.')
    }
    try {
      return await readFile(path)
    } finally {
      await unlink(path)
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
    return { ready, send, shot, close }
  } catch (error) {
    await close().catch(() => {})
    throw error
  }
}
