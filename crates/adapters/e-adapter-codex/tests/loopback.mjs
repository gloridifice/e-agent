// Run with the dispatch_native executable built by Cargo; never uses a model account.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { respond } from '../../../../tools/acceptance/codex.mjs';

const executable = resolve(process.argv[2]);
const home = await mkdtemp(join(tmpdir(), 'e-codex-loopback-'));
let count = 0;
let failure;
const server = createServer(async (req, res) => {
    try {
        if (req.method !== 'POST' || req.url !== '/v1/responses' || req.headers.authorization) {
            throw new Error(`Unexpected request: ${req.method} ${req.url}`);
        }
        let body = '';
        for await (const chunk of req.setEncoding('utf8')) {
            body += chunk;
            if (body.length > 1024 * 1024) throw new Error('Oversized request');
        }
        const { model, stream, input } = JSON.parse(body);
        const text = JSON.stringify(input);
        const expected = ['Staged loopback input one', 'Staged loopback input two'];
        const matches = count === 2 ? expected.every(s => text.includes(s)) : text.includes(expected[count]);
        if (model !== 'gpt-5.5' || stream !== true || count > 2 || !matches) {
            throw new Error(`Unexpected model request ${count + 1}`);
        }
        count++;
        respond(res, count <= 2 ? `staged-loopback-answer-${count}` : 'Staged loopback summary');
    } catch (error) {
        failure ??= error;
        res.writeHead(400).end('Unexpected loopback request');
    }
});

try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const base = `http://127.0.0.1:${server.address().port}`;
    await writeFile(join(home, 'config.toml'), `
model = "gpt-5.5"
model_provider = "offline"
openai_base_url = "${base}/v1"
chatgpt_base_url = "${base}"
cli_auth_credentials_store = "file"
check_for_update_on_startup = false
[analytics]
enabled = false
[skills]
include_instructions = false
[features]
plugins = false
enable_request_compression = false
[model_providers.offline]
name = "Offline"
base_url = "${base}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
`);
    const env = { ...process.env };
    for (const name of Object.keys(env)) {
        if (/^(OPENAI_|AZURE_OPENAI_|CODEX_|(HTTP|HTTPS|ALL|NO)_PROXY$)/i.test(name)) delete env[name];
    }
    Object.assign(env, {
        CODEX_HOME: home, E_CODEX_LOOPBACK: base,
        HTTP_PROXY: base, HTTPS_PROXY: base, ALL_PROXY: base, NO_PROXY: '127.0.0.1,localhost,::1',
    });
    const worker = spawn(executable, ['loopback'], { stdio: 'inherit', env });
    const [exit] = await once(worker, 'exit');
    if (failure) throw failure;
    if (exit !== 0 || count !== 3) throw new Error(`Worker exit ${exit}; ${count}/3 loopback requests`);
} finally {
    server.close();
    server.closeAllConnections();
    await rm(home, { recursive: true, force: true, maxRetries: 8, retryDelay: 100 });
}
