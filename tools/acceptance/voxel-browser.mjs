import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { constants, lstat, mkdtemp, open, readFile, realpath, stat } from 'node:fs/promises';
import { createServer, request } from 'node:http';
import { extname, isAbsolute, join, relative } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { terminate } from './process.mjs';

const host = '127.0.0.1';
const cap = 24 * 1024 * 1024;
const mime = { '.js': 'text/javascript', '.mjs': 'text/javascript', '.html': 'text/html', '.css': 'text/css',
  '.json': 'application/json', '.png': 'image/png', '.svg': 'image/svg+xml', '.txt': 'text/plain' };
export const inside = (root, file) => {
  const rel = relative(root, file);
  return rel !== '..' && !rel.startsWith('..\\') && !rel.startsWith('../') && !isAbsolute(rel);
};
async function listen(handle) {
  const server = createServer(handle);
  server.listen(0, host);
  await once(server, 'listening');
  const port = server.address().port;
  return { server, port, origin: `http://${host}:${port}`, close: () => {
    const closed = once(server, 'close');
    server.close();
    server.closeAllConnections();
    return closed;
  } };
}
export async function serveGame(workspace, deps) {
  const root = await realpath(workspace);
  const three = join(deps, 'node_modules/three');
  return listen(async (req, res) => {
    try {
      if (!['GET', 'HEAD'].includes(req.method)) return res.writeHead(405).end();
      const path = decodeURIComponent(new URL(req.url, 'http://localhost').pathname);
      const library = /^\/vendor\/(three\.(module|core)\.js|LICENSE)$/.test(path);
      if (path === '/favicon.ico') return res.writeHead(204).end();
      if (!library && path.split('/').some(p => p.startsWith('.'))) return res.writeHead(404).end();
      const file = library ? join(three, path.endsWith('/LICENSE') ? 'LICENSE' : `build/${path.split('/').at(-1)}`)
        : await realpath(join(root, path === '/' ? 'index.html' : path));
      if ((!library && !inside(root, file)) || !((await stat(file)).isFile())) return res.writeHead(404).end();
      const type = mime[extname(file)] ?? 'text/plain';
      res.writeHead(200, { 'Content-Type': type, 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff',
        'Content-Security-Policy': "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; media-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'" });
      res.end(req.method === 'HEAD' ? undefined : await readFile(file));
    } catch { if (!res.headersSent) res.writeHead(404); res.end(); }
  });
}

const hostedTools = new Set(['browser_navigate', 'browser_navigate_back', 'browser_snapshot',
  'browser_take_screenshot', 'browser_click', 'browser_press_key', 'browser_drag', 'browser_hover',
  'browser_tabs', 'browser_wait_for', 'browser_console_messages', 'browser_network_requests', 'browser_resize', 'browser_close']);
const shots = ['01-before.png', '02-built.png', '03-reset.png'];

function allowsCall(call, args, urls, setup) {
  if (setup && call.name === 'browser_evaluate') return true;
  if (!hostedTools.has(call.name) || call.navigation === false) return false;
  if (args?.url !== undefined && !urls.includes(args.url)) return false;
  if (call.name === 'browser_take_screenshot') {
    return call.id != null && !!call.screenshot && (args.type === undefined || args.type === 'png');
  }
  return args?.filename === undefined;
}

function scopeTools(tools, urls) {
  const allowed = tools.filter(t => hostedTools.has(t.name));
  for (const tool of allowed) {
    const schema = tool.inputSchema, fields = schema.properties;
    if (fields.url) fields.url.enum = urls;
    if (tool.name === 'browser_take_screenshot') {
      fields.filename = { type: 'string', enum: shots, description: 'Required QA evidence filename.' };
      fields.type.enum = ['png'];
      schema.required = [...new Set([...(schema.required ?? []), 'filename'])];
    } else {
      delete fields.filename;
    }
  }
  return allowed;
}

export async function startMcp({ deps, workspace, output, origin, log, retain, signal, setup = false }) {
  const root = await realpath(output), game = await realpath(workspace);
  if (!(await lstat(output)).isDirectory() || inside(game, root) || inside(root, game))
    throw Error('MCP output must be a separate real directory outside the game workspace');
  const urls = [origin, `${origin}/`];
  const cli = join(deps, 'node_modules/@playwright/mcp/cli.js');
  const nonce = randomBytes(16).toString('hex');
  const path = `/mcp/${nonce}`;
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    /^(PATH|PATHEXT|SystemRoot|WINDIR|TEMP|TMP|USERPROFILE|LOCALAPPDATA|APPDATA|SYSTEMDRIVE)$/i.test(key)));
  Object.assign(env, { PLAYWRIGHT_BROWSERS_PATH: join(deps, 'browser'),
    // 0.0.86's optional SSE heartbeat closes the HTTP session on an unanswered ping.
    // This bounded, one-case server already has an owner and a hard teardown deadline.
    PLAYWRIGHT_MCP_PING_TIMEOUT_MS: '0' });
  const child = spawn(process.execPath, [cli, '--host', host, '--port', '0', '--headless', '--isolated', '--sandbox',
    '--ignore-roots', '--allowed-origins', origin, '--block-service-workers', '--no-webmcp', '--output-dir', root,
    '--viewport-size', '1280x800', '--timeout-navigation', '20000', '--console-level', 'warning', '--image-responses', 'allow'],
  { env, cwd: root, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
  child.on('error', () => log('server_spawn_error'));
  child.stdout.resume();
  let out = '';
  const started = new Promise((resolve, reject) => {
    child.on('exit', () => reject(Error('official MCP exited')));
    child.on('error', reject);
    const startup = text => {
      out = (out + text).slice(-4096);
      const port = Number(out.match(/Listening on http:\/\/127\.0\.0\.1:(\d+)/)?.[1]);
      if (port > 0) {
        child.stderr.off('data', startup).resume();
        resolve(port);
      }
    };
    child.stderr.setEncoding('utf8').on('data', startup);
  });
  let proxy;
  try {
    const upstream = await Promise.race([started, sleep(15_000, null, { ref: false, signal }).then(() => { throw Error('official MCP startup timeout'); })]);
    log('server_started', { pid: child.pid, transport: 'streamable-http', heartbeat: 'disabled' });
    let seq = 0;
    const calls = [], connections = new Map();
    const connectionNumber = id => {
      if (typeof id !== 'string' || !id.length) return undefined;
      if (!connections.has(id)) connections.set(id, connections.size + 1);
      return connections.get(id);
    };
    proxy = await listen(async (req, res) => {
      if (req.url !== path || !['GET', 'POST', 'DELETE'].includes(req.method)) return res.writeHead(404).end();
      let length = 0, message, call, shotFile;
      const chunks = [];
      try {
        for await (const block of req) {
          length += block.length;
          if (length > 1024 * 1024) return res.writeHead(413).end();
          chunks.push(block);
        }
        if (req.method === 'POST') {
          message = JSON.parse(Buffer.concat(chunks));
          if (message?.jsonrpc !== '2.0') return res.writeHead(400).end();
          if (typeof message.method !== 'string') {
            if (!req.headers['mcp-session-id'] || !['string', 'number'].includes(typeof message.id) ||
              Object.hasOwn(message, 'result') === Object.hasOwn(message, 'error')) return res.writeHead(400).end();
            log('client_response', { error: Object.hasOwn(message, 'error') });
          } else {
            const name = message.method === 'tools/call' && typeof message.params?.name === 'string'
              && /^browser_[a-z0-9_]{1,80}$/.test(message.params.name) ? message.params.name : undefined;
            const args = message.params?.arguments;
            call = { ordinal: ++seq, id: message.id ?? null, method: message.method, name, connection: connectionNumber(req.headers['mcp-session-id']),
              // Do not retain arbitrary source, query strings, paths, headers or tool outputs.
              navigation: name === 'browser_navigate' ? urls.includes(args?.url) : undefined,
              screenshot: name === 'browser_take_screenshot' && shots.includes(args?.filename) ? args.filename : undefined };
            calls.push(call);
            log('request', call);
            if (message.method === 'tools/call' && !allowsCall(call, args, urls, setup)) {
              call.success = false;
              log('blocked_tool', call);
              return res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({ jsonrpc: '2.0', id: message.id, error: { code: -32602, message: 'Tool or arguments outside QA browser scope' } }));
            }
          }
        }
      } catch { return res.writeHead(400).end(); }
      if (call?.screenshot) {
        // Playwright 0.0.86 resolves explicit names against cwd, not --output-dir.
        // Give even overlapping captures of the same stage their own empty directory.
        try {
          const dir = await mkdtemp(join(root, 'shot-'));
          shotFile = join(dir, call.screenshot);
          message.params.arguments.filename = relative(root, shotFile);
        } catch {
          call.success = false;
          log('proxy_error', { ordinal: call.ordinal });
          return res.writeHead(502).end();
        }
      }
      const headers = Object.fromEntries(['accept', 'content-type', 'mcp-session-id', 'mcp-protocol-version', 'last-event-id']
        .filter(name => req.headers[name] != null).map(name => [name, req.headers[name]]));
      const peer = request({ host, port: upstream, method: req.method, path: '/mcp', headers }, other => {
        if (!call || other.statusCode >= 400) log('http_status', { method: req.method, status: other.statusCode,
          sessionHeader: headers['mcp-session-id'] != null, ordinal: call?.ordinal });
        const scopeList = !setup && call?.method === 'tools/list' && call.id != null && other.statusCode === 200;
        // Do not publish a successful screenshot before its evidence is committed.
        const buffered = scopeList || !!shotFile;
        if (!buffered) res.writeHead(other.statusCode, other.headers);
        let size = 0;
        const response = [];
        other.on('data', chunk => {
          size += chunk.length;
          if (call && size <= cap) response.push(chunk);
        });
        other.on('end', async () => {
          if (!call || call.id == null) return;
          try {
            if (size > cap) throw Error('response cap');
            const payload = Buffer.concat(response).toString('utf8');
            const sse = (other.headers['content-type'] ?? '').includes('text/event-stream');
            const replies = sse
              ? payload.split(/\r?\n\r?\n/).map(part => part.split(/\r?\n/).filter(line => line.startsWith('data:'))
                .map(line => line.slice(5).trimStart()).join('\n')).filter(Boolean).map(line => JSON.parse(line))
              : [JSON.parse(payload)];
            const reply = replies.find(value => value.id === call.id);
            if (!reply) throw Error('response identity');
            const success = !!reply.result && !reply.error && reply.result.isError !== true;
            if (Number.isSafeInteger(reply.error?.code)) call.rpcError = reply.error.code;
            if (reply.result?.isError === true) call.toolError = true;
            if (call.method === 'initialize') {
              call.server = reply.result?.serverInfo?.name;
              call.connection = connectionNumber(other.headers['mcp-session-id']);
            }
            if (scopeList) {
              if (replies.length !== 1) throw Error('unexpected inventory stream');
              if (reply.result) reply.result.tools = scopeTools(reply.result.tools, urls);
              const body = JSON.stringify(reply);
              const headers = { ...other.headers };
              delete headers['content-length'];
              res.writeHead(other.statusCode, headers).end(sse ? `event: message\ndata: ${body}\n\n` : body);
            }
            if (call.method === 'tools/list') call.tools = reply.result?.tools?.map(t => t.name).filter(n => /^browser_[a-z0-9_]+$/.test(n));
            if (call.name === 'browser_console_messages') {
              const summary = reply.result?.content?.map(c => c.type === 'text' ? c.text : '').join('\n');
              call.consoleErrors = Number(summary?.match(/Total messages: \d+ \(Errors: (\d+), Warnings: \d+\)/)?.[1] ?? -1);
            }
            if (shotFile && success) {
              if (other.statusCode !== 200) throw Error('screenshot HTTP failure');
              await retain(call.screenshot, await readSavedShot(shotFile), call.ordinal);
            }
            call.success = success;
            log('result', call);
          } catch {
            call.success = false;
            log('unusable_result', { ordinal: call.ordinal, id: call.id, status: other.statusCode });
          } finally {
            if (buffered && !res.headersSent) {
              if (scopeList || size > cap) res.writeHead(502).end();
              else res.writeHead(other.statusCode, other.headers).end(Buffer.concat(response));
            }
          }
        });
        other.on('error', () => { if (call) call.success = false; log('upstream_error', { ordinal: call?.ordinal }); res.destroy(); });
        if (!buffered) other.pipe(res);
      });
      peer.on('error', () => { if (call) call.success = false; log('proxy_error', { ordinal: call?.ordinal }); if (!res.headersSent) res.writeHead(502); res.end(); });
      res.on('close', () => { if (!res.writableFinished) peer.destroy(); });
      peer.end(shotFile ? JSON.stringify(message) : Buffer.concat(chunks));
    });
    return { url: `${proxy.origin}${path}`, calls, pid: child.pid, close: async () => {
      await proxy.close();
      await terminate(child);
      log('server_exited', { pid: child.pid });
    } };
  } catch (error) {
    await proxy?.close();
    await terminate(child);
    throw error;
  }
}

async function readSavedShot(file) {
  const info = await lstat(file, { bigint: true });
  if (!info.isFile() || info.nlink !== 1n || info.size < 24 || info.size > cap || await realpath(file) !== file)
    throw Error('invalid screenshot file');
  const handle = await open(file, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
  try {
    const current = await handle.stat({ bigint: true });
    if (current.dev !== info.dev || current.ino !== info.ino || current.size !== info.size || current.nlink !== 1n)
      throw Error('screenshot changed before capture');
    const png = Buffer.alloc(Number(info.size));
    const { bytesRead } = await handle.read(png);
    if (bytesRead !== png.length || png.toString('hex', 0, 8) !== '89504e470d0a1a0a') throw Error('invalid screenshot PNG');
    return png;
  } finally { await handle.close(); }
}

export async function probeMcp(mcp, origin, signal) {
  let id = 0, session;
  async function rpc(method, params, notification = false) {
    const response = await fetch(mcp.url, { method: 'POST', signal, headers: {
      'Content-Type': 'application/json', Accept: 'application/json, text/event-stream',
      ...(session ? { 'Mcp-Session-Id': session, 'MCP-Protocol-Version': '2025-03-26' } : {}),
    }, body: JSON.stringify({ jsonrpc: '2.0', id: notification ? undefined : ++id, method, params }) });
    if (!response.ok) throw Error(`MCP ${method} HTTP ${response.status}`);
    session ??= response.headers.get('mcp-session-id');
    if (notification) return;
    const text = await response.text();
    const reply = JSON.parse(text.match(/^data:\s*(\{.*\})$/m)?.[1] ?? text);
    if (reply.id !== id || reply.error || !reply.result || reply.result.isError) throw Error(`MCP ${method} failed`);
    return reply.result;
  }
  const server = await rpc('initialize', { protocolVersion: '2025-03-26', capabilities: {}, clientInfo: { name: 'voxel-setup-only', version: '1.0.0' } });
  await rpc('notifications/initialized', undefined, true);
  const { tools } = await rpc('tools/list');
  if (origin) {
    await rpc('tools/call', { name: 'browser_navigate', arguments: { url: `${origin}/` } });
    const webgl = await rpc('tools/call', { name: 'browser_evaluate', arguments: { function: '() => document.body.dataset.webgl' } });
    if (!/WebGL/.test(webgl.content?.map(c => c.text ?? '').join(''))) throw Error('bundled Three.js did not create WebGL in official MCP browser');
    await rpc('tools/call', { name: 'browser_take_screenshot', arguments: { type: 'png', filename: '01-before.png' } });
    await rpc('tools/call', { name: 'browser_close', arguments: {} });
  }
  return { server: server.serverInfo, tools: tools.map(t => t.name) };
}
