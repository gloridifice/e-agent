"""Run an isolated DSH ACP lifecycle probe against a loopback Messages fixture."""
import argparse
from collections import deque
import ctypes
import http.server
import json
import os
from pathlib import Path
import queue
import re
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('launcher', type=Path, help='path to the separately installed DSH package lib/bin.js')
checks = parser.add_mutually_exclusive_group()
checks.add_argument('--check-cancel-descendant-settlement', action='store_true',
                    help='release the blocked child after the cancel reply and check for late parent output')
checks.add_argument('--check-close-descendant-abort', action='store_true',
                    help='require the blocked descendant request to abort on an explicit session close')
checks.add_argument('--check-close-descendant-job', action='store_true',
                    help='check that explicit close joins an active native child shell job (Windows)')
checks.add_argument('--check-close-mcp-descendant', action='store_true',
                    help='check whether close joins a subprocess owned by a session-scoped stdio MCP server')
checks.add_argument('--serve-fixture', action='store_true',
                    help='serve the isolated model and MCP fixtures until stdin closes')
checks.add_argument('--serve-continuation-fixture', action='store_true',
                    help='serve the isolated service continuation fixture with provider observations')
checks.add_argument('--check-resume', action='store_true',
                    help='verify exact cross-process ACP resume with renewed HTTP MCP and loopback context')
checks.add_argument('--check-approval-context', action='store_true',
                    help='require full tool context before the native one-time approval decision')
args = parser.parse_args()
if (args.check_close_descendant_job or args.check_close_mcp_descendant) and os.name != 'nt':
    parser.error('the process handle probes need Windows')
binary = args.launcher.resolve(strict=True)
node = shutil.which('node.exe') or shutil.which('node')
if not node:
    parser.error('Node.js is required')
try:
    from compression import zstd
except ImportError:
    zstd = None
zstd_cli = shutil.which('zstd')
if (args.check_resume or args.serve_continuation_fixture) and zstd is None and not zstd_cli:
    parser.error('continuation checks need Python 3.14 or the zstd CLI')
slow_inference = threading.Event()
release_slow = threading.Event()
retiring_inference = threading.Event()
child_inference = threading.Event()
release_child = threading.Event()
watch_child_abort = threading.Event()
child_aborted = threading.Event()
watch_child_job = threading.Event()
job_command = None
model_paths = []
route_budgets = {}
fixture_failed = threading.Event()
model_progress = deque(maxlen=16)
resume_inputs = []
resume_mcp = set()


def read_log(path):
    return (zstd.decompress(path.read_bytes()) if zstd is not None else
            subprocess.check_output([zstd_cli, '-dcq', str(path)], timeout=5))


def append_unknown_event(path):
    last = json.loads(read_log(path).splitlines()[-1])
    row = (json.dumps({'seq': last['seq'] + 1, 'time': last['time'],
                       'type': 'fixture/unknown-event', 'data': {}}) + '\n').encode()
    encoded = (zstd.compress(row, options={zstd.CompressionParameter.checksum_flag: 1})
               if zstd is not None else subprocess.run([zstd_cli, '--check', '-cq'], input=row,
                                                       capture_output=True, check=True, timeout=5).stdout)
    with path.open('ab') as log:
        log.write(encoded)
    assert read_log(path).splitlines()[-1] == row.rstrip(b'\n')


class Messages(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            self.respond()
        except Exception:
            fixture_failed.set()
            raise

    def do_GET(self):
        self.send_error(405)

    def respond(self):
        req = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        if args.check_resume and self.path in ('/mcp-before', '/mcp-after'):
            method = req['method']
            assert self.headers['Authorization'] == f'Bearer local{self.path[4:]}'
            if 'id' not in req:
                self.send_response(202)
                self.end_headers()
                return
            if method == 'initialize':
                result = {'protocolVersion': req['params']['protocolVersion'],
                          'serverInfo': {'name': 'fixture', 'version': '0'}, 'capabilities': {'tools': {}}}
            elif method == 'tools/list':
                resume_mcp.add(self.path)
                result = {'tools': [{'name': 'continuity' + self.path[4:].replace('-', '_'),
                                     'description': 'Local continuity fixture',
                                     'inputSchema': {'type': 'object'}}]}
            else:
                assert method in ('server/discover', 'resources/list', 'prompts/list'), method
                result = {'tools': [], 'resources': [], 'prompts': []}
            body = json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        model_paths.append(self.path)
        assert self.path in ('/v1/messages', '/v1/messages?beta=true'), self.path
        prompt = next((m['content'] for m in reversed(req['messages']) if m['role'] == 'user'), '')
        prompt_blocks = [block.get('text', '') for block in prompt if isinstance(block, dict)] if isinstance(prompt, list) else [prompt]
        request_text = '\n'.join(prompt_blocks).split('\n<user_request>\n', 1)[-1].split('\n<historical-reference>', 1)[0]
        markers = re.findall(r'probe-(?:managed-parent|managed-retire|managed-child|first|second|cancel|recovery|parent|child|approval|side|history)', request_text)
        tool_results = {block.get('tool_use_id') for block in prompt if isinstance(block, dict) and block.get('type') == 'tool_result'} if isinstance(prompt, list) else set()
        if 'toolu_capture_read' in tool_results:
            assert 'synthetic replay sample' in json.dumps(prompt), 'the real read did not return fixture content'
            marker = 'probe-first'
        elif 'toolu_probe_approval' in tool_results:
            marker = 'probe-approval'
        elif 'toolu_probe_search' in tool_results or 'toolu_probe_read' in tool_results:
            marker = 'probe-history'
        elif 'toolu_probe_managed_retire' in tool_results:
            marker = 'probe-managed-retire'
        else:
            marker = markers[-1] if markers else 'probe-parent'
        if req['model'] in ('route-alpha', 'route-beta'):
            marker = 'probe-' + req['model']
            thinking = req['thinking']
            assert thinking['type'] == 'enabled' and thinking['budget_tokens'] > 0, thinking
            route_budgets[marker] = thinking['budget_tokens']
            if len(route_budgets) == 2:
                assert route_budgets['probe-route-beta'] > route_budgets['probe-route-alpha'], route_budgets
        managed_result = any('<e_task_result>' in text.splitlines() for text in prompt_blocks)
        if managed_result:
            assert 'reply probe-managed-child' in json.dumps(prompt), prompt
            marker = 'managed-result-consumed'
            if 'probe-return-once' in request_text:
                payload, = re.findall(r'<e_task_result>\n(.*?)\n</e_task_result>', request_text, re.S)
                task = json.loads(payload)
                assert task['result'] == 'reply probe-managed-child'
                marker = 'managed-recovered-' + task['task_id']
        history = json.dumps(req['messages'])
        if (args.check_resume or args.serve_continuation_fixture) and req.get('tools') and marker in ('probe-first', 'probe-second', 'probe-cancel', 'probe-recovery'):
            assert self.headers['x-api-key'] == 'sk-local-acp-probe'
            resume_inputs.append({'marker': marker, 'counts': [history.count(s) for s in
                                  ('probe-first', 'reply probe-first', 'probe-second', 'reply probe-second', 'probe-recovery')],
                                  'tools': [tool['name'] for tool in req['tools'] if 'continuity_' in tool['name']],
                                  'thinking': req.get('thinking'), 'model': req['model'],
                                  'readIdCount': history.count('toolu_capture_read'),
                                  'readResultCount': history.count('synthetic replay sample'),
                                  'lastUser': '\n'.join(prompt_blocks)})
        has_job = 'toolu_probe_job' in history
        # The root's follow-up can also quote the child's prompt. Hold only the
        # child's own tool-enabled model call, not a title request or the root.
        is_child = ((marker == 'probe-child' or has_job) and req.get('tools')
                    and 'toolu_probe_subagent' not in history)
        if is_child:
            marker = 'probe-child'
        spawn_child = marker == 'probe-parent' and 'toolu_probe_subagent' not in history
        model_progress.append({'case': marker, 'approvalResult': 'toolu_probe_approval' in tool_results,
                               'opensNativeChild': spawn_child, 'childInference': bool(is_child)})
        spawn_job = is_child and watch_child_job.is_set() and not has_job
        if is_child and not spawn_job:
            child_inference.set()
            if watch_child_abort.is_set():
                end = time.monotonic() + 16
                while not release_child.is_set() and time.monotonic() < end:
                    if not select.select([self.connection], [], [], 0.1)[0]:
                        continue
                    try:
                        incoming = self.connection.recv(1, socket.MSG_PEEK)
                    except ConnectionResetError:
                        incoming = b''
                    if not incoming:
                        child_aborted.set()
                        return
                    raise AssertionError('unexpected data after the blocked child request body')
                if not release_child.is_set():
                    raise AssertionError('timed out observing the child request abort')
            else:
                release_child.wait(12)
        if spawn_child:
            assert 'subagent' in {tool['name'] for tool in req['tools']}
        if marker == 'probe-cancel':
            slow_inference.set()
            release_slow.wait(12)
        events = [
            {'type':'message_start','message':{'id':'msg_'+marker,'type':'message','role':'assistant','model':req['model'],'content':[],'stop_reason':None,'stop_sequence':None,'usage':{'input_tokens':20,'output_tokens':0}}},
            {'type':'content_block_start','index':0,'content_block':{'type':'text','text':''}},
            {'type':'content_block_delta','index':0,'delta':{'type':'text_delta','text':'reply '+marker}},
            {'type':'content_block_stop','index':0},
            {'type':'message_delta','delta':{'stop_reason':'end_turn','stop_sequence':None},'usage':{'output_tokens':4}},
            {'type':'message_stop'},
        ]
        spawn_approval = marker == 'probe-approval' and 'toolu_probe_approval' not in history
        managed_id = 'toolu_probe_managed_retire' if marker == 'probe-managed-retire' else 'toolu_probe_managed'
        spawn_managed = marker in ('probe-managed-parent', 'probe-managed-retire') and managed_id not in history
        if 'toolu_probe_managed_retire' in tool_results:
            retiring_inference.set()
            release_slow.wait(20)
        if marker == 'probe-managed-child':
            assert not any(tool['name'].endswith('e_delegate') for tool in req.get('tools', [])), 'managed credentials leaked to child'
        lookup = None
        if marker == 'probe-side':
            assert 'Inspect only' in request_text and 'probe-second' in history
            assert not any(t['name'].endswith('e_history_search') for t in req.get('tools', []))
        if marker == 'probe-history':
            assert 'history_omitted' in history and 'probe-second' in history and 'probe-side' not in history
            if not tool_results:
                assert 'probe-first' not in history
                lookup = ('toolu_probe_search', 'e_history_search', {'keyword':'probe-first','kind':'user'})
            else:
                result = next(block['content'] for block in prompt if block['type'] == 'tool_result')
                if isinstance(result, list):
                    result = ''.join(block.get('text', '') for block in result)
                payload = json.loads(result)
                if 'toolu_probe_search' in tool_results:
                    lookup = ('toolu_probe_read', 'e_history_read', {'id':payload['records'][0]['id']})
                else:
                    assert payload['message']['text'] == 'probe-first'
        spawn_read = (Path(directory, 'sample.txt').exists() and marker == 'probe-first'
                      and 'toolu_capture_read' not in history)
        if Path(directory, 'sample.txt').exists() and marker == 'probe-second':
            assert 'reply probe-first' in history, 'the second request lost its first answer'
        if lookup or spawn_child or spawn_job or spawn_approval or spawn_managed or spawn_read:
            if spawn_read:
                tool_id, name, tool_input = 'toolu_capture_read', 'read', {'file_path':'sample.txt'}
                assert name in {tool['name'] for tool in req['tools']}
            elif lookup:
                tool_id, suffix, tool_input = lookup
                name, = [tool['name'] for tool in req['tools'] if tool['name'].endswith(suffix)]
            elif spawn_managed:
                names = [tool['name'] for tool in req.get('tools', [])]
                name = next((candidate for candidate in names if candidate.endswith('e_delegate')), None)
                assert name, f'DSH did not discover the managed tool: {names}'
                tool_id = managed_id
                tool_input = {'agent':'dsh', 'label':'Probe', 'prompt':'probe-managed-child'}
            elif spawn_approval:
                tool_id, name = 'toolu_probe_approval', 'pwsh'
                tool = next(tool for tool in req['tools'] if tool['name'] == name)
                assert 'sandbox_permissions' in tool['input_schema']['properties'], tool
                tool_input = approval_input()
            elif spawn_child:
                tool_id, name = 'toolu_probe_subagent', 'subagent'
                tool_input = {'prompt':'probe-child','description':'Probe descendant settlement','name':'acp-probe-child'}
            else:
                tool_id, name = 'toolu_probe_job', 'pwsh'
                assert any(tool['name'] == name for tool in req['tools']), 'child has no native pwsh tool'
                tool_input = {'command':job_command,'description':'Hold a temporary probe job','workdir':directory}
            events[1:5] = [
                {'type':'content_block_start','index':0,'content_block':{'type':'tool_use','id':tool_id,'name':name,'input':{}}},
                {'type':'content_block_delta','index':0,'delta':{'type':'input_json_delta','partial_json':json.dumps(tool_input)}},
                {'type':'content_block_stop','index':0},
                {'type':'message_delta','delta':{'stop_reason':'tool_use','stop_sequence':None},'usage':{'output_tokens':8}},
            ]
        body = ''.join(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n" for event in events).encode()
        try:
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except (ConnectionAbortedError, ConnectionResetError, BrokenPipeError):
            pass


def approval_input():
    return {'command': 'Write-Output approval-fixture-only', 'description': 'Review a harmless fixture',
            'workdir': directory, 'sandbox_permissions': 'danger-full-access',
            'justification': 'Exercise the native one-time ACP decision with a loopback model fixture.'}


class ProbeServer(http.server.ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


MCP_FIXTURE = '''\
import json, os, subprocess, sys, time
from pathlib import Path
if sys.argv[1:] == ['helper']:
    pid_file = Path('mcp-helper-pid.tmp')
    pid_file.write_text(str(os.getpid()), encoding='ascii')
    pid_file.rename('mcp-helper-pid')
    until = time.monotonic() + 22
    while not Path('mcp-helper-release').exists() and time.monotonic() < until:
        time.sleep(0.05)
else:
    subprocess.Popen([sys.executable, __file__, 'helper'], stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for line in sys.stdin:
        frame = json.loads(line)
        if 'id' not in frame:
            continue
        result = {'tools': []}
        if frame['method'] == 'initialize':
            result = {'protocolVersion': frame['params']['protocolVersion'],
                      'serverInfo': {'name': 'fixture', 'version': '0'}, 'capabilities': {'tools': {}}}
        print(json.dumps({'jsonrpc': '2.0', 'id': frame['id'], 'result': result}), flush=True)
'''


def open_live_process(pid):
    from ctypes import wintypes
    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    kernel.WaitForSingleObject.restype = wintypes.DWORD
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    handle = kernel.OpenProcess(0x00100000, False, pid)  # SYNCHRONIZE
    assert handle, ctypes.WinError(ctypes.get_last_error())
    if kernel.WaitForSingleObject(handle, 0) != 258:  # WAIT_TIMEOUT
        kernel.CloseHandle(handle)
        raise AssertionError('fixture process was not live before cancel')
    return kernel, handle


with ProbeServer(('127.0.0.1', 0), Messages) as server, tempfile.TemporaryDirectory(prefix='e-dsh-acp-') as directory:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    if args.serve_fixture or args.serve_continuation_fixture:
        fixture = Path(directory) / 'mcp-fixture.py'
        fixture.write_text(MCP_FIXTURE, encoding='utf-8')
        print(json.dumps({'cwd': directory, 'node': node, 'launcher': str(binary),
                          'baseUrl': f'http://127.0.0.1:{server.server_port}',
                          'mcp': {'name':'fixture','command':sys.executable,'args':[str(fixture)],'env':[]}}), flush=True)
        try:
            for line in sys.stdin:
                if line.strip() == 'progress':
                    print(json.dumps(list(model_progress)), flush=True)
                elif line.strip() == 'continuation-inputs':
                    print(json.dumps(resume_inputs), flush=True)
                elif line.strip() == 'append-unknown-event':
                    artifact, = Path(directory, 'home', 'sessions').rglob('session.v4.jsonl.zstd')
                    append_unknown_event(artifact)
                    print('true', flush=True)
                elif line.startswith('persisted-inputs '):
                    sid = line.split()[1]
                    assert re.fullmatch(r'[0-9a-f-]{36}', sid)
                    artifact, = Path(directory, 'home', 'sessions').glob(f'*/{sid}/session.v4.jsonl.zstd')
                    rows = [json.loads(row) for row in read_log(artifact).splitlines()]
                    assert rows[0]['id'] == sid
                    inputs = [row['data']['content'][0]['text'] for row in rows if row['type'] == 'user/message'
                              and row['data']['source'] == {'kind': 'user'}]
                    print(json.dumps(inputs), flush=True)
                elif line.strip() == 'wait-slow':
                    print(json.dumps(slow_inference.wait(8)), flush=True)
                elif line.strip() == 'wait-retiring':
                    print(json.dumps(retiring_inference.wait(8)), flush=True)
                elif line.strip() == 'wait-child':
                    print(json.dumps(child_inference.wait(8)), flush=True)
                elif line.strip() == 'release-child':
                    release_child.set()
        finally:
            release_slow.set()
            release_child.set()
            (Path(directory) / 'mcp-helper-release').touch()
            server.shutdown()
        sys.exit(int(fixture_failed.is_set()))
    env = {key: value for key, value in os.environ.items()
           if not key.upper().startswith(('DSH_', 'DEEPSEEK_'))
           and key.upper() not in ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NODE_USE_ENV_PROXY')}
    env.update(DSH_HOME=str(Path(directory) / 'home'), HOME=directory, USERPROFILE=directory,
               DEEPSEEK_BASE_URL=f'http://127.0.0.1:{server.server_port}',
               DEEPSEEK_API_KEY='sk-local-acp-probe', DSH_TELEMETRY_DISABLED='1', NO_PROXY='127.0.0.1,localhost')
    if args.check_approval_context:
        env['DSH_PERMISSION_MODE'] = 'workspace-write'
    if args.check_resume:
        keep = {'PATH', 'WINDIR', 'SYSTEMROOT', 'SYSTEMDRIVE', 'PATHEXT', 'COMSPEC', 'TEMP', 'TMP',
                'HOME', 'USERPROFILE', 'DSH_HOME', 'DSH_TELEMETRY_DISABLED', 'NO_PROXY',
                'DEEPSEEK_BASE_URL', 'DEEPSEEK_API_KEY'}
        env = {key: value for key, value in env.items() if key.upper() in keep}
        env.update(APPDATA=directory, LOCALAPPDATA=directory, XDG_CONFIG_HOME=directory,
                   XDG_CACHE_HOME=directory, XDG_DATA_HOME=directory, XDG_STATE_HOME=directory,
                   NODE_USE_ENV_PROXY='1', HTTP_PROXY=env['DEEPSEEK_BASE_URL'],
                   HTTPS_PROXY=env['DEEPSEEK_BASE_URL'], ALL_PROXY=env['DEEPSEEK_BASE_URL'])
        Path(directory, 'sample.txt').write_text('synthetic replay sample', encoding='utf-8')

    children = []

    def start():
        child = subprocess.Popen([node, str(binary), '--profile', 'acp'], cwd=directory, env=env,
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        children.append(child)
        frames = queue.Queue()
        def receive():
            for line in child.stdout:
                try:
                    frames.put(json.loads(line))
                except ValueError as error:
                    frames.put(error)
                    break
            frames.put(None)
        threading.Thread(target=receive, daemon=True).start()
        return child, frames

    proc, events = start()
    transcript = []
    pending = {}
    job_handle = None
    job_pid = None
    job_marker = Path(directory).name
    job_command = f"Start-Sleep -Seconds 22 # {job_marker}"

    def job_is_running():
        global job_pid
        query = ('SELECT ProcessId FROM Win32_Process '
                 f"WHERE Name = 'pwsh.exe' AND CommandLine LIKE '%{job_marker}%'")
        script = f'(Get-CimInstance -Query "{query}").ProcessId'
        result = subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', script],
                                check=True, capture_output=True, text=True, timeout=5)
        pids = result.stdout.split()
        assert len(pids) <= 1, pids
        if pids:
            job_pid = int(pids[0])
        return job_pid is not None
    def send(method, params, id=None):
        req = {'jsonrpc':'2.0','method':method,'params':params}
        if id is not None:
            req['id'] = id
        proc.stdin.write((json.dumps(req)+'\n').encode())
        proc.stdin.flush()
    def await_reply(id, timeout=14):
        end = time.monotonic() + timeout
        while id not in pending:
            frame = events.get(timeout=max(0, end-time.monotonic()))
            if not isinstance(frame, dict):
                raise RuntimeError(f'DSH ACP ended before replying to {id}: {frame}')
            transcript.append(frame)
            if 'id' in frame and ('result' in frame or 'error' in frame):
                pending[frame['id']] = frame
        return pending.pop(id)
    def result(id):
        response = await_reply(id, timeout=45 if args.check_resume and id in (1, 6, 15) else 14)
        assert 'result' in response, response.get('error')
        return response['result']
    initialize_params = {'protocolVersion': 1, 'clientInfo': {'name': 'e-probe', 'version': '2.0.0'},
                         'clientCapabilities': {'fs': {'readTextFile': False, 'writeTextFile': False},
                                                'terminal': False}}
    workspace = str(Path(directory).resolve())
    def resume_mcp_config(phase):
        return [{'name': 'e-probe', 'type': 'http',
                 'url': f'http://127.0.0.1:{server.server_port}/mcp-{phase}',
                 'headers': [{'name': 'Authorization', 'value': f'Bearer local-{phase}'}]}]

    try:
        send('initialize', initialize_params, 1)
        initialized = result(1)
        caps = initialized.get('agentCapabilities', {})
        assert initialized['protocolVersion'] == 1
        mcp_servers = []
        if args.check_close_mcp_descendant:
            fixture = Path(directory) / 'mcp-fixture.py'
            fixture.write_text(MCP_FIXTURE, encoding='utf-8')
            mcp_servers.append({'name':'fixture','command':sys.executable,'args':[str(fixture)],'env':[]})
        if args.check_resume:
            mcp_servers = resume_mcp_config('before')
        send('session/new', {'cwd':workspace,'mcpServers':mcp_servers}, 2)
        created = result(2)
        sid = created['sessionId']
        def prompt(id, marker):
            send('session/prompt', {'sessionId':sid,'prompt':[{'type':'text','text':marker}]}, id)
        if args.check_close_mcp_descendant:
            prompt(3, 'probe-cancel')
            assert slow_inference.wait(8), 'slow prompt did not reach loopback model'
            pid_file = Path(directory) / 'mcp-helper-pid'
            end = time.monotonic() + 3
            while not pid_file.exists() and time.monotonic() < end:
                time.sleep(0.05)
            helper_pid = int(pid_file.read_text(encoding='ascii'))
            kernel, job_handle = open_live_process(helper_pid)
            send('session/cancel', {'sessionId':sid})
            cancelled = result(3)['stopReason']
            assert cancelled == 'cancelled', cancelled

            def helper_live():
                status = kernel.WaitForSingleObject(job_handle, 0)
                assert status in (0, 258), ctypes.WinError(ctypes.get_last_error())
                return status == 258

            assert helper_live(), 'stdio MCP helper exited before close'
            send('session/close', {'sessionId':sid}, 4)
            close_reply = result(4)
            live_at_close = helper_live()
            proc.stdin.close()
            exit_code = proc.wait(timeout=6)
            live_after_exit = helper_live()
            print(json.dumps({'helperPid':helper_pid,'stopReason':cancelled,'closeResult':close_reply,
                              'helperLiveAfterCancel':True,'helperLiveAtClose':live_at_close,
                              'dshExitCodeAfterStdinClose':exit_code,'helperLiveAfterDshExit':live_after_exit}),
                  flush=True)
            assert not live_at_close, 'session/close acknowledged while the stdio MCP helper was alive'
            sys.exit(0)

        if args.check_approval_context:
            prompt(3, 'probe-approval')
            while True:
                frame = events.get(timeout=10)
                assert isinstance(frame, dict), frame
                if frame.get('method') == 'session/request_permission':
                    params = frame['params']
                    call = params['toolCall']
                    previous = [item['params']['update'] for item in transcript
                                if item.get('method') == 'session/update'
                                and item['params']['sessionId'] == params['sessionId']
                                and item['params']['update'].get('toolCallId') == call['toolCallId']]
                    context = {**(previous[-1] if previous else {}), **call}
                    options = params['options']
                    print(json.dumps({'sessionId': params['sessionId'],
                                      'requestToolCall': call, 'previousToolUpdates': previous,
                                      'optionKinds': [o['kind'] for o in options]}), flush=True)
                    assert context.get('title') == 'pwsh' and context.get('rawInput') == approval_input(), \
                        'DSH requested approval before supplying the tool name and full arguments'
                    reject = next(option for option in options if option['kind'] == 'reject_once')
                    proc.stdin.write((json.dumps({'jsonrpc':'2.0','id':frame['id'],'result':{'outcome':{'outcome':'selected','optionId':reject['optionId']}}})+'\n').encode())
                    proc.stdin.flush()
                    assert result(3)['stopReason'] == 'end_turn'
                    sys.exit(0)
                assert frame.get('id') != 3, f'DSH completed without a native permission request: {transcript!r}'
                transcript.append(frame)

        def check_prompt(id, marker):
            start = len(transcript)
            prompt(id, marker)
            stop = result(id)['stopReason']
            assert stop == 'end_turn', stop
            updates = [frame['params']['update'].get('content',{}).get('text','') for frame in transcript[start:] if frame.get('method') == 'session/update' and frame['params']['sessionId'] == sid and frame['params']['update'].get('sessionUpdate') == 'agent_message_chunk']
            assert f'reply {marker}' in ''.join(updates), updates
            return stop
        if args.check_resume:
            assert initialized['agentInfo'] == {'name': 'deepseek-harness-acp', 'version': '0.0.1'}
            assert {'list', 'resume', 'close'} <= caps['sessionCapabilities'].keys()
            assert not caps.get('loadSession') and caps['mcpCapabilities']['http']
            artifact, = Path(env['DSH_HOME']).rglob(f'{sid}/session.v4.jsonl.zstd')
            def rows():
                raw = read_log(artifact)
                assert raw.endswith(b'\n')
                return [json.loads(row) for row in raw.splitlines()]

            check_prompt(3, 'probe-first')
            end = time.monotonic() + 2
            while True:
                settled = rows()
                if settled[-1]['type'] == 'turn/end' or time.monotonic() >= end:
                    break
                time.sleep(0.025)
            assert settled[0]['id'] == sid and settled[0]['cwd'] == workspace and settled[0]['version'] == 4
            assert [r['seq'] for r in settled[1:]] == list(range(len(settled) - 1))
            assert settled[-1]['type'] == 'turn/end' and settled[-1]['data']['reason'] == {'kind': 'completed'}
            assert [r['data']['callId'] for r in settled if r['type'] == 'tool/call'] == ['toolu_capture_read']
            assert [r['data']['message']['toolCallId'] for r in settled if r['type'] == 'tool/result'] == ['toolu_capture_read']
            send('session/list', {'cwd': workspace}, 4)
            assert sid not in {entry['sessionId'] for entry in result(4)['sessions']}
            send('session/close', {'sessionId': sid}, 5)
            result(5)
            proc.stdin.close()
            assert proc.wait(timeout=8) == 0
            closed = rows()
            assert closed[:len(settled)] == settled
            proc, events = start()
            send('initialize', initialize_params, 6)
            result(6)
            wrong_cwd = Path(directory, 'wrong-cwd')
            wrong_cwd.mkdir()
            send('session/resume', {'sessionId': sid, 'cwd': str(wrong_cwd), 'mcpServers': []}, 7)
            assert 'error' in await_reply(7), 'wrong workspace accepted'
            send('session/list', {'cwd': workspace}, 8)
            assert [e for e in result(8)['sessions'] if e['sessionId'] == sid] == [{'sessionId': sid, 'cwd': workspace}]
            before = len(transcript)
            send('session/resume', {'sessionId': sid, 'cwd': workspace, 'mcpServers': resume_mcp_config('after')}, 9)
            response = result(9)
            assert set(response) == {'configOptions'}
            assert not any('method' in frame for frame in transcript[before:]), 'resume replayed historical updates'
            reopened = rows()
            assert reopened[:len(closed)] == closed
            seed, = reopened[len(closed):]
            assert seed['type'] == 'session/end-seed' and seed['seq'] == closed[-1]['seq'] + 1 and seed['data'] == {}
            model = next(o for o in response['configOptions'] if o['id'] == 'model')
            target = next(o['value'] for group in model['options'] for o in group['options']
                          if json.loads(o['value']) == ['deepseek-official', 'deepseek-v4-pro'])
            assert model['currentValue'] != target
            send('session/set_config_option', {'sessionId': sid, 'configId': 'model', 'value': target}, 10)
            options = {o['id']: o for o in result(10)['configOptions']}
            assert options['model']['currentValue'] == target
            effort = options['reasoning_effort']
            choice = 'off'
            assert effort['currentValue'] != choice and choice in {o['value'] for o in effort['options']}
            send('session/set_config_option', {'sessionId': sid, 'configId': effort['id'], 'value': choice}, 11)
            assert next(o for o in result(11)['configOptions'] if o['id'] == effort['id'])['currentValue'] == choice
            assert resume_mcp == {'/mcp-before', '/mcp-after'}, 'new MCP inventory not listed before input'
            check_prompt(12, 'probe-second')
            assert not fixture_failed.is_set()
            assert len(resume_inputs) == 3, resume_inputs
            first, read_followup, continued = resume_inputs
            for previous in (first, read_followup):
                assert previous['marker'] == 'probe-first' and previous['counts'] == [1, 0, 0, 0, 0]
                tool, = previous['tools']
                assert tool.endswith('continuity_before')
            assert continued['marker'] == 'probe-second' and continued['counts'] == [2, 1, 1, 0, 0]
            tool, = continued['tools']
            assert tool.endswith('continuity_after')
            assert first['thinking']['type'] == 'enabled' and continued['thinking']['type'] == 'disabled'
            assert first['model'] == 'deepseek-v4-flash' and continued['model'] == 'deepseek-v4-pro'
            assert continued['readIdCount'] == 2 and continued['readResultCount'] == 1
            assert 'probe-second' in continued['lastUser'] and 'probe-first' not in continued['lastUser']
            assert '<historical-reference>' not in continued['lastUser']
            send('session/list', {'cwd': workspace}, 13)
            assert sid not in {entry['sessionId'] for entry in result(13)['sessions']}

            owner = proc, events
            proc, events = start()
            send('initialize', initialize_params, 15)
            result(15)
            send('session/list', {'cwd': workspace}, 16)
            assert [entry for entry in result(16)['sessions'] if entry['sessionId'] == sid] == [{'sessionId': sid, 'cwd': workspace}]
            send('session/resume', {'sessionId': sid, 'cwd': workspace, 'mcpServers': []}, 17)
            assert 'error' in await_reply(17), 'a competing process acquired the live write lease'
            proc.stdin.close()
            assert proc.wait(timeout=8) == 0
            proc, events = owner

            prompt(18, 'probe-cancel')
            assert slow_inference.wait(8)
            send('session/cancel', {'sessionId': sid})
            assert result(18)['stopReason'] == 'cancelled'
            send('session/close', {'sessionId': sid}, 19)
            result(19)
            stops = [row['data']['reason']['kind'] for row in rows() if row['type'] == 'turn/end']
            assert stops == ['completed', 'completed', 'aborted'], stops
            assert len(resume_inputs) == 4 and resume_inputs[-1]['marker'] == 'probe-cancel'
            assert not fixture_failed.is_set()
            print(json.dumps({'resumeReply': sorted(response), 'effort': choice,
                              'lifecycle': seed['type'], 'completedNativeInputs': 3, 'mcpRenewed': True,
                              'crossProcessListIsNotIdleProof': True, 'persistedTurnStops': stops}))
            sys.exit(0)
        first = check_prompt(3, 'probe-first')
        second = check_prompt(4, 'probe-second')
        prompt(5, 'probe-cancel')
        assert slow_inference.wait(8), 'slow prompt did not reach loopback model'
        prompt(6, 'probe-overlap')
        overlap = await_reply(6).get('error',{}).get('code')
        assert overlap is not None
        send('session/cancel', {'sessionId':sid})
        cancelled = result(5)['stopReason']
        assert cancelled == 'cancelled', cancelled
        recovery = check_prompt(7, 'probe-recovery')
        release_slow.set()
        def wait_for_child(prompt_id, ready=child_inference.is_set):
            end = time.monotonic() + 12
            while not ready() and time.monotonic() < end:
                try:
                    frame = events.get(timeout=0.3)
                except queue.Empty:
                    continue
                assert frame is not None and frame.get('id') != prompt_id, frame
                transcript.append(frame)
                if frame.get('method') == 'session/request_permission':
                    params = frame['params']
                    tool = json.dumps(params['toolCall'])
                    assert ('subagent' in tool.lower()
                            or (watch_child_job.is_set() and job_command in tool)), params['toolCall']
                    allow = next(option for option in params['options'] if option['kind'] == 'allow_once')
                    proc.stdin.write((json.dumps({'jsonrpc':'2.0','id':frame['id'],'result':{'outcome':{'outcome':'selected','optionId':allow['optionId']}}})+'\n').encode())
                    proc.stdin.flush()
            assert ready(), 'native child did not reach the probe checkpoint'

        prompt(8, 'probe-parent')
        wait_for_child(8)
        prompt(9, 'probe-overlap')
        assert await_reply(9).get('error', {}).get('code') == -32602
        assert 8 not in pending, 'parent ACP prompt completed while native child was blocked'
        release_child.set()
        descendant = result(8)['stopReason']
        assert descendant == 'end_turn', descendant
        send('session/close', {'sessionId':sid}, 10)
        result(10)
        child_inference.clear()
        release_child.clear()
        send('session/new', {'cwd':str(Path(directory).resolve()),'mcpServers':[]}, 11)
        sid = result(11)['sessionId']
        if args.check_close_descendant_abort:
            watch_child_abort.set()
        if args.check_close_descendant_job:
            watch_child_job.set()
        prompt(12, 'probe-parent')
        if args.check_close_descendant_job:
            wait_for_child(12, job_is_running)
            kernel, job_handle = open_live_process(job_pid)
        else:
            wait_for_child(12)
        send('session/cancel', {'sessionId':sid})
        child_cancellation = result(12)['stopReason']
        assert child_cancellation == 'cancelled', child_cancellation
        if args.check_cancel_descendant_settlement:
            release_child.set()
            end = time.monotonic() + 6
            while time.monotonic() < end:
                try:
                    frame = events.get(timeout=max(0, end - time.monotonic()))
                except queue.Empty:
                    break
                assert isinstance(frame, dict), frame
                if frame.get('method') == 'session/update' and frame['params']['sessionId'] == sid:
                    update = frame['params']['update']
                    if update.get('sessionUpdate') == 'agent_message_chunk':
                        raise AssertionError(f'Parent emitted new text after matching cancelled reply and before any subsequent prompt: {update["content"]}')
        if args.check_close_descendant_abort:
            child_was_aborted_on_cancel = child_aborted.is_set()
        if job_handle:
            assert kernel.WaitForSingleObject(job_handle, 0) == 258, 'fixture process had already exited before close'
        send('session/close', {'sessionId':sid}, 13)
        result(13)
        if job_handle:
            exit_at_close = kernel.WaitForSingleObject(job_handle, 0)
            assert exit_at_close in (0, 258), ctypes.WinError(ctypes.get_last_error())
            assert exit_at_close == 0, 'close acknowledged while the native child shell was alive'
            print('Fixture process exit was observable via its process handle at the close reply.')
        if args.check_close_descendant_abort:
            assert child_aborted.wait(2), 'close succeeded without a blocked child request abort'
            prompt(16, 'probe-overlap')
            assert await_reply(16).get('error', {}).get('code') == -32602, 'closed session was still usable'
            print(json.dumps({'childRequestAbortedBeforeClose': child_was_aborted_on_cancel,
                              'childRequestAbortedByClose': True, 'closedSessionRejectsPrompt': True}))
        release_child.set()
        send('session/new', {'cwd':str(Path(directory).resolve()),'mcpServers':[]}, 14)
        sid = result(14)['sessionId']
        slow_inference.clear()
        release_slow.clear()
        prompt(15, 'probe-cancel')
        assert slow_inference.wait(8)
        proc.kill()
        proc.wait()
        while (frame := events.get(timeout=4)) is not None:
            assert isinstance(frame, dict) and frame.get('id') != 15, frame
        print(json.dumps({'protocolVersion':initialized['protocolVersion'],'mcpCapabilities':caps.get('mcpCapabilities'),'promptStops':[first,second,cancelled,recovery,descendant,child_cancellation],'overlapError':overlap,'modelRequests':len(model_paths),'updatesPrecedeTerminalReply':True,'parentWaitedForNativeChild':True,'closedWhileMockChildWasBlocked':True,'processDeathProducedNoTerminalReply':True}))
    finally:
        release_slow.set()
        release_child.set()
        if args.check_close_mcp_descendant:
            (Path(directory) / 'mcp-helper-release').touch()
        for child in reversed(children):
            child.stdin.close()
            try:
                child.wait(timeout=6)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
        if job_handle:
            kernel.WaitForSingleObject(job_handle, 24000)
            kernel.CloseHandle(job_handle)
        server.shutdown()
