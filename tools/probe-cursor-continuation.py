#!/usr/bin/env python3
"""Read-only ACP discovery; --live uses exactly two prompts in a new trusted workspace."""

import argparse
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import tempfile
import threading
import time
import uuid


class Peer:
    def __init__(self, node, entry, cwd, profile):
        env = dict(os.environ, CURSOR_CONFIG_DIR=str(profile),
                   CURSOR_INVOKED_AS='cursor-agent', NO_OPEN_BROWSER='1')
        for key in ('CURSOR_API_KEY', 'GROK_BUILD_API_KEY', 'XAI_API_KEY'):
            env.pop(key, None)
        self.proc = subprocess.Popen([node, entry, 'acp'], cwd=cwd, env=env, text=True,
                                     encoding='utf-8', stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL)
        self.frames = queue.Queue()
        self.next_id = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.proc.stdout:
            self.frames.put(json.loads(line))
        self.frames.put(None)

    def __enter__(self):
        try:
            self.call('initialize', {'protocolVersion': 1, 'clientCapabilities': {}})
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        self.proc.stdin.close()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()

    def send(self, **msg):
        self.proc.stdin.write(json.dumps(dict(jsonrpc='2.0', **msg)) + '\n')
        self.proc.stdin.flush()

    def call(self, method, params):
        self.next_id += 1
        self.send(id=self.next_id, method=method, params=params)
        updates = []
        deadline = time.monotonic() + 70
        while True:
            frame = self.frames.get(timeout=max(0, deadline - time.monotonic()))
            if frame is None:
                raise RuntimeError(f'{method}: stdout closed')
            if 'method' in frame and 'id' in frame:
                self.send(id=frame['id'], error={'code': -32601, 'message': 'Not supported by probe'})
                raise RuntimeError(f'{method}: unexpected reverse request (refused)')
            if frame.get('method') == 'session/update':
                updates.append(frame['params'])
            if frame.get('id') == self.next_id:
                if 'error' in frame:
                    raise RuntimeError(f"{method}: ACP error {frame['error']['code']}")
                return frame['result'], updates


def text(updates, kind):
    return ''.join(u['update']['content']['text'] for u in updates
                   if u['update']['sessionUpdate'] == kind and u['update'].get('content', {}).get('type') == 'text')


def database(path):
    print('durable files:', [(p.name, p.stat().st_size) for p in sorted(path.iterdir())])


def confirm_answer(reply, output):
    if output.strip() == 'Upgrade your plan to continue':
        raise RuntimeError('Cursor denied model inference: Upgrade your plan to continue')
    assert reply['stopReason'] == 'end_turn' and output.strip() == 'cedar-14927', 'native turn not verified'


def run(args, cwd, root):
    profiles = [root / 'first', root / 'second']
    for profile in profiles:
        profile.mkdir()
    with Peer(args.node, args.entry, cwd, profiles[0]) as peer:
        models, _ = peer.call('cursor/list_available_models', {})
        if not args.live:
            print(json.dumps(models))
            return
        params = {'cwd': str(cwd), 'mcpServers': []}
        created, _ = peer.call('session/new', params)
        sid = created['sessionId']
        assert uuid.UUID(sid)
        print('native session:', sid, flush=True)
        confirmed, _ = peer.call('session/set_config_option', {'sessionId': sid, 'configId': 'model', 'value': args.model})
        assert any(option['id'] == 'model' and option['currentValue'] == args.model
                   for option in confirmed['configOptions']), 'Cursor did not confirm the selected model'
        first = 'Reply with exactly cedar-14927, no tools and no explanation.'
        reply, updates = peer.call('session/prompt', {'sessionId': sid, 'prompt': [{'type': 'text', 'text': first}]})
        output = text(updates, 'agent_message_chunk')
        confirm_answer(reply, output)
        database(profiles[0] / 'acp-sessions' / sid)
    origin = profiles[0] / 'acp-sessions' / sid
    database(origin)
    shutil.copytree(origin, profiles[1] / 'acp-sessions' / sid)
    with Peer(args.node, args.entry, cwd, profiles[1]) as peer:
        listing, _ = peer.call('session/list', {'cwd': str(cwd)})
        assert [s['sessionId'] for s in listing['sessions']] == [sid]
        loaded, replay = peer.call('session/load', {**params, 'sessionId': sid})
        assert loaded.get('sessionId', sid) == sid
        assert replay and all(update['sessionId'] == sid for update in replay)
        assert text(replay, 'user_message_chunk') == first
        assert text(replay, 'agent_message_chunk') == output
        print('exact private replay:', [u['update']['sessionUpdate'] for u in replay], flush=True)
        second = 'Repeat only the code word from your previous answer. Do not use tools.'
        reply, updates = peer.call('session/prompt', {'sessionId': sid, 'prompt': [{'type': 'text', 'text': second}]})
        output = text(updates, 'agent_message_chunk')
        confirm_answer(reply, output)
        print('second request carried only new input; native reply:', output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--node', type=Path, required=True)
    parser.add_argument('--entry', type=Path, required=True)
    parser.add_argument('--workspace-parent', type=Path, required=True)
    parser.add_argument('--live', action='store_true')
    parser.add_argument('--model')
    args = parser.parse_args()
    if args.live and not args.model:
        parser.error('--live requires a specifically selected low-cost --model')
    with tempfile.TemporaryDirectory(prefix='cursor-acp-work-', dir=args.workspace_parent.resolve()) as cwd:
        with tempfile.TemporaryDirectory(prefix='cursor-acp-proof-') as profiles:
            run(args, Path(cwd), Path(profiles))


if __name__ == '__main__':
    main()
