// Minimal local MCP peer, also used by the Responses loopback to check real tool outcomes.
import { strict as assert } from 'node:assert';
import { glob, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { respond } from '../../../../tools/acceptance/codex.mjs';

if (process.argv[2] === 'mcp-peer') {
    for await (const line of createInterface({ input: process.stdin })) {
        const { id, method, params } = JSON.parse(line);
        if (id == null) continue;
        const result = method === 'initialize'
            ? { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'probe', version: '1' } }
            : method === 'tools/list' ? { tools: [{ name: 'probe_echo', description: 'echo',
                inputSchema: { type: 'object', properties: { value: { type: 'string' } } },
                annotations: { readOnlyHint: false, destructiveHint: true } }] }
            : method === 'tools/call' && params.name === 'probe_echo' && params.arguments.value === 'fixture'
                ? { content: [{ type: 'text', text: 'mcp-ok' }] } : {};
        console.log(JSON.stringify({ jsonrpc: '2.0', id, result }));
    }
}

export function policyProbe(mode, workspace) {
    const limited = mode === 'policy-limited';
    const full = ['danger-full-access', 'on-request', 'user'];
    const manual = ['read-only', 'on-request', 'user'];
    const { plan, config, expected } = {
        policy: {
            plan: ['write', 'manual', 'automatic', 'again'],
            config: 'approvals_reviewer = "user"\n[windows]\nsandbox = "unelevated"',
            expected: [full, manual, ['read-only', 'on-request', 'auto_review'], full],
        },
        'policy-explicit': {
            plan: ['manual', 'again'],
            config: 'approval_policy = "on-request"',
            expected: [manual, full],
        },
        'policy-limited': {
            plan: ['extra', 'mcp', 'patch', 'overlay', 'grant', 'deny'],
            config: 'sandbox_mode = "read-only"\napproval_policy = "on-request"',
            expected: Array(6).fill(manual),
        },
        'policy-never': {
            plan: ['blocked'],
            config: 'approval_policy = "never"',
            expected: [['read-only', 'never', 'user']],
        },
    }[mode];
    let turn = 0, pending = false;
    return {
        config,
        features: limited ? 'exec_permission_approvals = true\nrequest_permissions_tool = true' : '',
        mcp: limited ? `[mcp_servers.probe]
command = ${JSON.stringify(process.execPath)}
args = [${JSON.stringify(fileURLToPath(import.meta.url))}, "mcp-peer"]
default_tools_approval_mode = "prompt"
omit_tools_from = ["code_mode", "deferred"]` : '',
        reply(res, { model, stream, input }) {
            const text = plan[turn];
            assert(model === 'gpt-5.5' && stream && text && input.findLast(i => i.role === 'user')?.content.some(c => c.text === text), 'unexpected turn');
            const call_id = `call_${turn}`;
            if (pending) {
                const result = input.find(i => i.type === (text === 'patch' ? 'custom_tool_call_output' : 'function_call_output') && i.call_id === call_id);
                assert(result, 'missing tool outcome');
                const output = JSON.stringify(result.output);
                const processError = output.match(/CreateProcessAsUserW failed: \d+/)?.[0];
                if (processError) throw new Error(`${text}: ${processError}`);
                if (text === 'mcp') assert(output.includes('mcp-ok'), 'MCP peer did not execute');
                else if (text === 'patch') assert(output.includes('Exit code: 0'), 'patch failed');
                else if (text === 'blocked') {
                    assert(!output.includes('probe-ok') && /approval policy is Never/i.test(output), 'expected native Never refusal');
                    console.log('blocked: native Never rejected escalation');
                } else if (text === 'grant') {
                    const grant = JSON.parse(result.output);
                    assert(grant.scope === 'turn' && grant.permissions.file_system?.write?.[0] === workspace, 'missing scoped grant');
                } else if (text === 'deny') assert(!output.includes('probe-ok') && /reject|declin|denied/i.test(output), 'missing explicit rejection');
                else {
                    if (/approval policy is Never/i.test(output)) throw new Error(`${text}: native Never rejected escalation`);
                    assert(output.includes('probe-ok') && output.includes('exited with code 0'), `${text}: command did not succeed`);
                    console.log(`${text}: PowerShell exit 0, probe-ok`);
                }
            } else if (!['manual', 'automatic'].includes(text)) {
                pending = true;
                const permissions = { network: { enabled: false }, file_system: { write: [workspace] } };
                const command = { login: false, cmd: `Write-Output probe-ok; Set-Content -Path ${text}.txt -Value probe-ok` };
                if (text === 'overlay') Object.assign(command, { sandbox_permissions: 'with_additional_permissions', additional_permissions: permissions });
                else if (text !== 'write') Object.assign(command, { sandbox_permissions: 'require_escalated', justification: 'probe' });
                const id = `resp_${turn}`;
                const call = { id: `fc_${turn}`, type: 'function_call', call_id, status: 'completed' };
                const item = text === 'patch' ? { ...call, type: 'custom_tool_call', name: 'apply_patch', input: '*** Begin Patch\n*** Add File: patch.txt\n+probe-ok\n*** End Patch' }
                    : text === 'mcp' ? { ...call, name: 'probe_echo', namespace: 'mcp__probe', arguments: JSON.stringify({ value: 'fixture' }) }
                    : text === 'grant' ? { ...call, name: 'request_permissions', arguments: JSON.stringify({ permissions }) }
                    : { ...call, name: 'exec_command', arguments: JSON.stringify(command) };
                const events = [
                    { type: 'response.created', response: { id, status: 'in_progress' } },
                    { type: 'response.output_item.added', output_index: 0, item: { ...item, status: 'in_progress', [text === 'patch' ? 'input' : 'arguments']: '' } },
                    { type: 'response.output_item.done', output_index: 0, item },
                    { type: 'response.completed', response: { id, status: 'completed', output: [item] } },
                ];
                res.writeHead(200, { 'Content-Type': 'text/event-stream' });
                return res.end(events.map(event => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(''));
            }
            pending = false;
            turn++;
            respond(res, `settled-${text}`);
        },
        async verify(home) {
            assert.equal(turn, plan.length);
            const contexts = [];
            for await (const path of glob('sessions/**/*.jsonl', { cwd: home })) {
                for (const line of (await readFile(join(home, path), 'utf8')).trim().split('\n')) {
                    const { type, payload } = JSON.parse(line);
                    if (type === 'turn_context') contexts.push([payload.sandbox_policy.type, payload.approval_policy, payload.approvals_reviewer]);
                }
            }
            assert.deepEqual(contexts, expected);
            console.log('Native turn contexts:', contexts);
        },
    };
}
