#!/usr/bin/python3 -I
"""One Pi JSONL turn that stays open until the host sends abort."""
import json
import os
from pathlib import Path
import re
import sys


def option(name):
    return sys.argv[sys.argv.index(name) + 1]


def emit(kind, **data):
    print(json.dumps(dict(type=kind, **data)), flush=True)


model = dict(id=option('--model'), provider=option('--provider'), name='Sample', contextWindow=65536)
session = os.path.join(option('--session-dir'), 'fixture.jsonl')
state = dict(sessionId='fixture', sessionFile=session, isStreaming=False, model=model, thinkingLevel='off')
responses = {
    'get_state': state,
    'get_commands': dict(commands=[]),
    'get_messages': dict(messages=[]),
    'get_available_models': dict(models=[model]),
    'get_session_stats': dict(sessionId='fixture', cost=0),
    'prompt': dict(disposition='started'),
}
hook = next(Path(arg) for arg in sys.argv if arg.endswith('pie-permission.mjs'))
title = re.search(r'const title = "([^"]+)"', hook.read_text(encoding='utf-8')).group(1)
for suffix in ['ready', 'bridge'] if 'EAGENT_APP_BRIDGE_URL' in os.environ else ['ready']:
    emit('extension_ui_request', id='notice', method='setStatus', statusKey=f'{title}-{suffix}', statusText='fixture')
for line in sys.stdin:
    request = json.loads(line)
    command = request['type']
    if command == 'extension_ui_response':
        with open(os.path.join(os.path.dirname(__file__), 'wire'), 'a') as wire:
            print(request['id'], request['confirmed'], file=wire)
        receipt = dict(id=call['id'], nonce=call['nonce'], allowed=request['confirmed'])
        emit('extension_ui_request', id='notice', method='setStatus', statusKey=f'{title}-result', statusText=json.dumps(receipt))
        if request['confirmed']:
            tool = dict(toolCallId='image', toolName='read')
            emit('tool_execution_start', **tool, args=dict(path='sample.png'))
            emit('tool_execution_end', **tool, isError=False, result=dict(content=[dict(type='text', text='Read image')]))
        continue
    if command in ('prompt', 'abort'):
        with open(os.path.join(os.path.dirname(__file__), 'wire'), 'a') as wire:
            if command == 'prompt':
                print(f"{model['provider']}/{model['id']}: {request['message']}", file=wire)
            else:
                print('abort', file=wire)
    emit('response', id=request['id'], command=command, success=True, data=responses.get(command, {}))
    if command == 'prompt':
        state['isStreaming'] = True
        emit('agent_start')
        emit('message_end', message=dict(role='user', content=request['message']))
        emit('turn_start')
        for delta in ['checking ', 'workspace']:
            emit('message_update', assistantMessageEvent=dict(type='text_delta', contentIndex=0, delta=delta))
        tool = dict(toolCallId='probe', toolName='bash')
        emit('tool_execution_start', **tool, args=dict(command='echo sample'))
        emit('tool_execution_end', **tool, isError=False, result=dict(content=[dict(type='text', text='sample output')]))
        call = dict(id='image', nonce='11111111-2222-4333-a444-000000000001', tool='read', input=dict(path='sample.png'))
        emit('extension_ui_request', id='read-once', method='confirm', title=title, message=json.dumps(call))
    elif command == 'abort':
        state['isStreaming'] = False
        emit('turn_end', message=dict(stopReason='aborted'))
        emit('agent_settled', aborted=True)
