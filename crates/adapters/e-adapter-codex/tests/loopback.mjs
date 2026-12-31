// Run with the dispatch_native executable built by Cargo; never uses a model account.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { respond } from '../../../../tools/acceptance/codex.mjs';

// On Windows, pass the codex_native executable and a policy case.
const mode = process.argv[3];
const cases = ['policy', 'policy-explicit', 'policy-limited', 'policy-never'];
if (mode && (process.platform !== 'win32' || !cases.includes(mode))) throw new Error(`Expected Windows case: ${cases.join(', ')}`);
const executable = resolve(process.argv[2]);
const root = await mkdtemp(join(tmpdir(), 'e-codex-loopback-'));
const home = join(root, 'home');
const probe = mode && (await import('./policy-loopback.mjs')).policyProbe(mode, join(root, 'work'));
let count = 0;
let failure;
const server = createServer(async (req, res) => {
    try {
        const profile = !probe && count >= 3;
        if (req.method !== 'POST' || req.url !== (profile ? '/work/responses' : '/v1/responses') || req.headers.authorization !== (profile ? 'Bearer mock-work-key' : undefined)) {
            throw new Error(`Unexpected request: ${req.method} ${req.url}`);
        }
        let body = '';
        for await (const chunk of req.setEncoding('utf8')) {
            body += chunk;
            if (body.length > 1024 * 1024) throw new Error('Oversized request');
        }
        if (probe) return probe.reply(res, JSON.parse(body));
        const { model, stream, input, reasoning } = JSON.parse(body);
        if (profile) {
            const prompt = ['Profile start', 'Profile resume'][count - 3];
            if (!prompt || !JSON.stringify(input).includes(prompt) || model !== 'gpt-5.4' || reasoning?.effort !== 'high') {
                throw new Error(`Incorrect profile request ${count + 1}`);
            }
            count++;
            return respond(res, 'Profile answer');
        }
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
    await mkdir(home);
    await writeFile(join(home, 'config.toml'), `
model = "gpt-5.5"
model_provider = "offline"
openai_base_url = "${base}/v1"
chatgpt_base_url = "${base}"
cli_auth_credentials_store = "file"
check_for_update_on_startup = false
${probe?.config ?? ''}
[analytics]
enabled = false
[skills]
include_instructions = false
[features]
${probe?.features ?? ''}
plugins = false
enable_request_compression = false
[model_providers.offline]
name = "Offline"
base_url = "${base}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
${probe?.mcp ?? ''}
`);
    await writeFile(join(home, 'invalid.config.toml'), 'model_provider = private-marker');
    await writeFile(join(home, 'work.config.toml'), `
model_provider = "work_only"
model = "gpt-5.4"
model_reasoning_effort = "high"
[model_providers.work_only]
name = "Work"
base_url = "${base}/work"
env_key = "MOCK_WORK_KEY"
wire_api = "responses"
supports_websockets = false
`);
    const env = {};
    if (probe) {
        for (const name of ['SystemRoot', 'WINDIR', 'PATH', 'PATHEXT', 'ComSpec', 'TEMP', 'TMP',
            'ProgramFiles', 'ProgramW6432', 'ProgramFiles(x86)', 'ProgramData', 'PSModulePath']) {
            if (process.env[name]) env[name] = process.env[name];
        }
        env.HOME = env.USERPROFILE = join(root, 'profile');
        env.APPDATA = join(env.USERPROFILE, 'AppData', 'Roaming');
        env.LOCALAPPDATA = join(env.USERPROFILE, 'AppData', 'Local');
        await mkdir(env.APPDATA, { recursive: true });
        await mkdir(env.LOCALAPPDATA, { recursive: true });
        env.EAGENT_CODEX_POLICY_TRACE = '1';
    } else {
        for (const name of Object.keys(process.env)) {
            if (!/^(OPENAI_|AZURE_OPENAI_|CODEX_|(HTTP|HTTPS|ALL|NO)_PROXY$)/i.test(name)) env[name] = process.env[name];
        }
    }
    Object.assign(env, {
        CODEX_HOME: home, E_CODEX_LOOPBACK: base, MOCK_WORK_KEY: 'mock-work-key',
        HTTP_PROXY: base, HTTPS_PROXY: base, ALL_PROXY: base, NO_PROXY: '127.0.0.1,localhost,::1',
    });
    const worker = spawn(executable, [probe ? 'policy-loopback' : 'loopback'], { stdio: 'inherit', env });
    const [exit] = await once(worker, 'exit');
    if (failure) throw failure;
    if (probe && exit === 0) await probe.verify(home);
    else if (exit !== 0 || count !== 5) throw new Error(`Worker exit ${exit}; ${count}/5 loopback requests`);
} finally {
    server.close();
    server.closeAllConnections();
    await rm(root, { recursive: true, force: true, maxRetries: 8, retryDelay: 100 });
}
