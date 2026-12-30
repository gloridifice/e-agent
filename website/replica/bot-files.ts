import { spawn } from 'node:child_process'
import { lstatSync, readFileSync, statSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import type { Plugin } from 'vite'

const directory = resolve(import.meta.dirname, 'fixtures/bot')
const chat = ['桌面端测试报告.md', '流式渲染回归清单.md']
const english = ['Desktop test report.md', 'Streaming checklist.md']
const shared = ['export-baseline.csv', 'checksums.txt', 'metrics.json', 'desktop-traces.zip', 'font-fallback.log']
const extra = ['发布检查清单.md', '候选版说明.pdf', '回归结果.xlsx', ...shared]
const route = '/__bot-demo/reveal'
const files = new Map([...chat, ...english, ...extra].map(name => ['/' + encodeURIComponent(name), resolve(directory, name)]))

function reveal(path: string) {
  if (process.platform === 'win32') return spawn('explorer.exe', ['/select,', path], { stdio: 'ignore' })
  if (process.platform === 'darwin') return spawn('open', ['-R', path], { stdio: 'ignore' })
  return spawn('dbus-send', [
    '--session', '--print-reply', '--dest=org.freedesktop.FileManager1', '/org/freedesktop/FileManager1',
    'org.freedesktop.FileManager1.ShowItems', 'array:string:' + pathToFileURL(path).href, 'string:',
  ], { stdio: 'ignore' })
}

export const botFiles: Plugin = {
  name: 'bot-demo-files',
  resolveId(id) {
    if (id === 'desktop:bot-files') return '\0desktop:bot-files'
  },
  load(id) {
    if (id !== '\0desktop:bot-files') return
    const describe = (name: string) => {
      const path = resolve(directory, name)
      this.addWatchFile(path)
      return { name, size: statSync(path).size, revealUrl: route + '/' + encodeURIComponent(name),
        url: 'data:application/octet-stream;base64,' + readFileSync(path).toString('base64') }
    }
    const document = (name: string) => ({ ...describe(name), text: readFileSync(resolve(directory, name), 'utf8') })
    const documents = { 'zh-CN': chat.map(document), en: english.map(document) }
    const statusFiles = { 'zh-CN': extra.map(describe), en: shared.map(describe) }
    return `export const documents = ${JSON.stringify(documents)}, statusFiles = ${JSON.stringify(statusFiles)}`
  },
  configureServer(server) {
    server.middlewares.use(route, (req, res) => {
      const finish = (status: number) => res.writeHead(status).end()
      const { host, origin } = req.headers
      if (req.method !== 'POST' || !host || !/^(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$/.test(host)
        || origin !== 'http://' + host || req.headers['sec-fetch-site'] !== 'same-origin'
        || !['127.0.0.1', '::1', '::ffff:127.0.0.1'].includes(req.socket.remoteAddress ?? '')) {
        return finish(403)
      }
      const path = files.get(req.url ?? '')
      if (!path || !lstatSync(path, { throwIfNoEntry: false })?.isFile()) return finish(404)
      const child = reveal(path)
      child.once('error', () => finish(500))
      if (process.platform === 'win32') child.once('spawn', () => finish(204))
      else child.once('exit', code => finish(code === 0 ? 204 : 500))
    })
  },
}
