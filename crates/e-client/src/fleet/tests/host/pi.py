#!/usr/bin/python3 -I
"""One Pi JSONL turn that stays open until the host sends abort."""
import json
import os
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
for line in sys.stdin:
    request = json.loads(line)
    command = request['type']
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
    elif command == 'abort':
        state['isStreaming'] = False
        emit('turn_end', message=dict(stopReason='aborted'))
        emit('agent_settled', aborted=True)
