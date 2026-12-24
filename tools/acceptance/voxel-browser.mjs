import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { readFile, realpath, stat } from 'node:fs/promises';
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

export async function startMcp({ deps, workspace, output, origin, log, retain, signal, setup = false }) {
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
    '--ignore-roots', '--allowed-origins', origin, '--block-service-workers', '--no-webmcp', '--output-dir', output,
    '--viewport-size', '1280x800', '--timeout-navigation', '20000', '--console-level', 'warning', '--image-responses', 'allow'],
  { env, cwd: workspace, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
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
      let length = 0, message, call;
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
            const name = message.method === 'tools/call' && /^browser_[a-z0-9_]{1,80}$/.test(message.params?.name) ? message.params.name : undefined;
            const args = message.params?.arguments;
            call = { ordinal: ++seq, id: message.id ?? null, method: message.method, name, connection: connectionNumber(req.headers['mcp-session-id']),
              // Do not retain arbitrary source, query strings, paths, headers or tool outputs.
              navigation: name === 'browser_navigate' ? args?.url === `${origin}/` || args?.url === origin : undefined,
              screenshot: name === 'browser_take_screenshot' && /^(01-before|02-built|03-reset)\.png$/.test(args?.filename ?? '') ? args.filename : undefined };
            calls.push(call);
            log('request', call);
            if (message.method === 'tools/call' && (!name || (!setup &&
              (!/^browser_(navigate|navigate_back|snapshot|take_screenshot|click|press_key|drag|hover|tabs|wait_for|console_messages|network_requests|resize|close)$/.test(name)
                || (name === 'browser_navigate' && !call.navigation)
                || (name === 'browser_take_screenshot' && !call.screenshot))))) {
              call.success = false;
              log('blocked_tool', call);
              return res.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({ jsonrpc: '2.0', id: message.id, error: { code: -32602, message: 'Tool or arguments outside QA browser scope' } }));
            }
          }
        }
      } catch { return res.writeHead(400).end(); }
      const headers = Object.fromEntries(['accept', 'content-type', 'mcp-session-id', 'mcp-protocol-version', 'last-event-id']
        .filter(name => req.headers[name] != null).map(name => [name, req.headers[name]]));
      const peer = request({ host, port: upstream, method: req.method, path: '/mcp', headers }, other => {
        if (!call || other.statusCode >= 400) log('http_status', { method: req.method, status: other.statusCode,
          sessionHeader: headers['mcp-session-id'] != null, ordinal: call?.ordinal });
        res.writeHead(other.statusCode, other.headers);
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
            const replies = (other.headers['content-type'] ?? '').includes('text/event-stream')
              ? payload.split(/\r?\n\r?\n/).map(part => part.split(/\r?\n/).filter(line => line.startsWith('data:'))
                .map(line => line.slice(5).trimStart()).join('\n')).filter(Boolean).map(line => JSON.parse(line))
              : [JSON.parse(payload)];
            const reply = replies.find(value => value.id === call.id);
            if (!reply) throw Error('response identity');
            call.success = !!reply.result && !reply.error && reply.result.isError !== true;
            if (Number.isSafeInteger(reply.error?.code)) call.rpcError = reply.error.code;
            if (reply.result?.isError === true) call.toolError = true;
            if (call.method === 'initialize') {
              call.server = reply.result?.serverInfo?.name;
              call.connection = connectionNumber(other.headers['mcp-session-id']);
            }
            if (call.method === 'tools/list') call.tools = reply.result?.tools?.map(t => t.name).filter(n => /^browser_[a-z0-9_]+$/.test(n));
            if (call.name === 'browser_console_messages') {
              const summary = reply.result?.content?.map(c => c.type === 'text' ? c.text : '').join('\n');
              call.consoleErrors = Number(summary?.match(/Total messages: \d+ \(Errors: (\d+), Warnings: \d+\)/)?.[1] ?? -1);
            }
            if (call.screenshot && call.success) {
              const image = reply.result.content?.find(c => c.type === 'image' && c.mimeType === 'image/png');
              const png = image ? Buffer.from(image.data, 'base64') : await readSavedShot(output, call.screenshot);
              retain(call.screenshot, png, call.ordinal);
            }
            log('result', call);
          } catch { call.success = false; log('unusable_result', { ordinal: call.ordinal, id: call.id, status: other.statusCode }); }
        });
        other.on('error', () => { if (call) call.success = false; log('upstream_error', { ordinal: call?.ordinal }); res.destroy(); });
        other.pipe(res);
      });
      peer.on('error', () => { if (call) call.success = false; log('proxy_error', { ordinal: call?.ordinal }); if (!res.headersSent) res.writeHead(502); res.end(); });
      res.on('close', () => { if (!res.writableFinished) peer.destroy(); });
      peer.end(Buffer.concat(chunks));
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

async function readSavedShot(workspace, filename) {
  const root = await realpath(workspace);
  const file = await realpath(join(root, filename));
  if (!inside(root, file) || (await stat(file)).size > cap) throw Error('screenshot is outside the workspace or exceeds the evidence cap');
  return readFile(file);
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
