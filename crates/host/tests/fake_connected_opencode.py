#!/usr/bin/env python3
"""External native ACP stdio oracle for OpenCode 2.x; never contacts a provider.
Model discovery (`models`) matches the 2.x plain provider/model contract (no --verbose).
Execution implements bounded NDJSON JSON-RPC 2.0 ACP (`opencode acp`)."""
import json
import os
import pathlib
import subprocess
import sys
import threading
import time
import urllib.request

root = pathlib.Path(__file__).parent
sys.stderr = (root / 'fixture-stderr').open('a', buffering=1)
write_lock = threading.Lock()
state_lock = threading.Condition()
pending_replies = {}
sessions_mcp = {}
sessions_model = {}
sessions_mode = {}
serial = 0


def stage(name):
    with (root / 'fixture-stages').open('a') as f:
        f.write(json.dumps({'time': time.monotonic(), 'pid': os.getpid(), 'stage': name}) + '\n')


def log(v):
    with write_lock:
        with (root / 'opencode-wire').open('a') as f:
            f.write(json.dumps(v) + '\n')


def send(msg):
    line = json.dumps(msg) + '\n'
    with write_lock:
        sys.stdout.write(line)
        sys.stdout.flush()


stage('start ' + repr(sys.argv[1:]))
if '--version' in sys.argv:
    print('2.6.7')
    sys.exit(0)
if original := os.environ.get('DECK2_TEST_EXPECT_ISOLATED_PROFILE'):
    config_home = pathlib.Path(os.environ['XDG_CONFIG_HOME'])
    assert config_home != pathlib.Path(original)
    assert 'OPENCODE_CONFIG' not in os.environ
    profile = json.loads((config_home / 'opencode/opencode.json').read_text())
    assert profile['mcp']['personal']['command'] == ['/usr/bin/true']
    assert 'deck' not in profile['mcp']
    assert not profile['plugin']
    assert 'deck-lead' not in profile['agent']
if '--verbose' in sys.argv:
    print('removed 1.x flag --verbose', file=sys.stderr)
    sys.exit(2)
if sys.argv[1:] == ['models', '--standalone']:
    for provider in ['a', 'b']:
        print(provider + '/model/revision')
    sys.exit(0)
if sys.argv[1:] == ['debug', 'config', '--standalone']:
    sources = [{'type':'document', 'info':{'permissions':[
        {'action':'shell','resource':'protected*','effect':'deny'}
    ]}}]
    managed = root / 'managed' / 'opencode.json'
    if managed.is_file():
        sources.append({'type':'document', 'info': json.loads(managed.read_text())})
    print(json.dumps(sources))
    sys.exit(0)
assert sys.argv[1:] == ['acp'], sys.argv

native = pathlib.Path(os.environ['XDG_DATA_HOME']) / 'opencode'
native.mkdir(parents=True, exist_ok=True)
sessions_file = native / 'fixture-sessions.json'
ALLOWED_MODELS = ['a/model/revision', 'b/model/revision']


def load_sessions():
    return json.loads(sessions_file.read_text()) if sessions_file.exists() else {}


def save_sessions(data):
    sessions_file.write_text(json.dumps(data))


def config_options(sid):
    model = sessions_model[sid]
    roles = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])["agents"]
    return [
        {
            'id': 'model',
            'name': 'Model',
            'type': 'select',
            'currentValue': model,
            'options': [{'value': m, 'name': m} for m in ALLOWED_MODELS],
        },
        {
            'id': 'mode',
            'name': 'Mode',
            'type': 'select',
            'currentValue': sessions_mode.get(sid, 'build'),
            'options': [{'value': key, 'name': key} for key in ['build', *roles]],
        },
    ]


def mcp_call(sid, name, args):
    spec = next((s for s in sessions_mcp.get(sid, []) if s.get('name') == 'deck'), None)
    assert spec is not None, 'deck MCP server missing from session mcpServers'
    headers = {'Content-Type': 'application/json'}
    for h in spec.get('headers', []):
        headers[h['name']] = h['value']
    payload = json.dumps({
        'jsonrpc': '2.0',
        'id': 1,
        'method': 'tools/call',
        'params': {'name': name, 'arguments': args},
    }).encode()
    req = urllib.request.Request(spec['url'], data=payload, headers=headers)
    return json.load(urllib.request.urlopen(req, timeout=5))


def request_permission(sid, tool_call, options=None):
    global serial
    with state_lock:
        serial += 1
        pid = f'perm_{serial}'
    if options is None:
        options = [
            {'optionId': 'once', 'name': 'Allow once', 'kind': 'allow_once'},
            {'optionId': 'always', 'name': 'Allow always', 'kind': 'allow_always'},
            {'optionId': 'reject', 'name': 'Reject once', 'kind': 'reject_once'},
        ]
    send({
        'jsonrpc': '2.0',
        'id': pid,
        'method': 'session/request_permission',
        'params': {
            'sessionId': sid,
            'toolCall': tool_call,
            'options': options,
        },
    })
    with state_lock:
        assert state_lock.wait_for(lambda: pid in pending_replies, timeout=20), 'permission did not settle'
        reply = pending_replies.pop(pid)
    log({'delivered': reply.get('result')})
    return reply.get('result')


def handle_prompt(req_id, params):
    sid = params['sessionId']
    blocks = params.get('prompt', [])
    model = sessions_model.get(sid, ALLOWED_MODELS[0])
    role = sessions_mode.get(sid)
    assert role and role != 'build', 'prompt before role binding'
    config = json.loads(os.environ['OPENCODE_CONFIG_CONTENT'])
    selected = config['agents'][role]
    assert selected['system'] and selected['permissions'] == config['permissions']
    assert {'action':'shell','resource':'protected*','effect':'deny'} in selected['permissions']
    log({'denied': [p['resource'] for p in selected['permissions'] if p['effect'] == 'deny']})
    log({'method': 'session/prompt', 'sessionId': sid, 'model': model, 'mode': role, 'id': req_id, 'pid': os.getpid()})
    text = '\n'.join(b.get('text', '') for b in blocks if b.get('type') == 'text')
    is_lead = 'Current host input reference:' in text
    log({'mcp': mcp_call(sid, 'deck_session_history', {})})

    if text.rsplit('Current input: ', 1)[-1].strip() == 'LOST_ACK':
        (root / 'ack-pending').touch()
        deadline = time.monotonic() + 10
        while not (root / 'release-ack').exists() and time.monotonic() < deadline:
            time.sleep(.01)
        os._exit(0)

    current = text.rsplit('Current input: ', 1)[-1].strip()
    if current == 'HANG_ABORT':
        child = subprocess.Popen([
            '/usr/bin/python3',
            '-c',
            'import signal,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);time.sleep(120)',
        ])
        pending = root / 'abort-child-pid.pending'
        pending.write_text(str(child.pid))
        pending.replace(root / 'abort-child-pid')
        while True:
            time.sleep(1)

    if current == 'STEER_WAIT':
        (root / 'prompt-running').write_text(str(req_id))
        deadline = time.monotonic() + 15
        while not (root / 'release-prompt').exists() and time.monotonic() < deadline:
            time.sleep(.01)
        if (root / 'steer-split-message').exists():
            send({
                'jsonrpc': '2.0',
                'method': 'session/update',
                'params': {
                    'sessionId': sid,
                    'update': {
                        'sessionUpdate': 'agent_message_chunk',
                        'messageId': 'msg_part_1',
                        'content': {'type': 'text', 'text': 'First segment.'},
                    },
                },
            })
            send({
                'jsonrpc': '2.0',
                'method': 'session/update',
                'params': {
                    'sessionId': sid,
                    'update': {
                        'sessionUpdate': 'agent_message_chunk',
                        'messageId': 'msg_part_2',
                        'content': {'type': 'text', 'text': 'Second segment.'},
                    },
                },
            })
            send({'jsonrpc': '2.0', 'id': req_id, 'result': {'stopReason': 'end_turn'}})
            return

    if not is_lead and (root / 'member-searches').exists():
        (root / 'member-searches').unlink()
        args = {'command': 'ls', 'path': '.'}
        reply = request_permission(sid, {
            'toolCallId': f'call_member_inspect_{req_id}',
            'name': 'execute', 'kind': 'other',
            'rawInput': {'code': f'return await tools.deck.deck_project_inspect({json.dumps(args)});'},
        })
        assert reply['outcome']['optionId'] == 'once'
        result = mcp_call(sid, 'deck_project_inspect', args)
        assert 'result' in result and not result['result'].get('isError')
        for i, cmd in enumerate(['sed -n 1,45p a', 'sed -n 620,680p b']):
            reply = request_permission(sid, {
                'toolCallId': f'call_member_{req_id}_{i}',
                'name': 'shell', 'kind': 'execute', 'title': cmd,
                'rawInput': {'command': cmd, 'workdir': str(pathlib.Path.cwd()), 'timeout': 120000 + 60000*i},
            })
            assert reply['outcome']['optionId'] == 'once'

    if current.startswith('SHELL_BAD_OPTIONS '):
        cmd = current[len('SHELL_BAD_OPTIONS '):]
        opts = json.loads((root / 'permission-options').read_text())
        request_permission(sid, {
            'toolCallId': f'call_shell_{req_id}',
            'name': 'shell',
            'title': cmd,
            'kind': 'execute',
            'rawInput': {
                'command': cmd,
                'workdir': str(pathlib.Path.cwd()),
            },
        }, options=opts)

    if current.startswith('EXECUTE_JS '):
        reply = request_permission(sid, {
            'toolCallId': f'call_js_{req_id}',
            'name': 'execute', 'kind': 'other',
            'rawInput': {'code': current[len('EXECUTE_JS '):]},
        })
        if current == 'EXECUTE_JS return await tools.deck.deck_task_list();' and reply['outcome'].get('optionId') == 'once':
            result = mcp_call(sid, 'deck_task_list', {})
            assert 'result' in result and not result['result'].get('isError')

    if current.startswith('SHELL_CMD '):
        cmd = current[len('SHELL_CMD '):]
        request_permission(sid, {
            'toolCallId': f'call_shell_{req_id}',
            'name': 'shell',
            'title': cmd,
            'kind': 'execute',
            'rawInput': {
                'command': cmd,
                'workdir': str(pathlib.Path.cwd()),
            },
        })

    if 'NATIVE_PERMISSION' in text:
        if 'LOCATION_' in text:
            target = pathlib.Path((root / 'external-file').read_text())
            if 'LOCATION_PRIVATE' in text:
                target = target.parent / '.gitconfig'
            for index in range(65 if 'LOCATION_BATCH' in current else 1):
                send({
                    'jsonrpc': '2.0',
                    'method': 'session/update',
                    'params': {
                        'sessionId': sid,
                        'update': {
                            'sessionUpdate': 'tool_call',
                            'toolCallId': f'call_loc_{req_id}_{index}',
                            'title': 'read',
                            'kind': 'read',
                            'status': 'in_progress',
                            'rawInput': {'filePath': str(target)},
                        },
                    },
                })
                request_permission(sid, {
                    'toolCallId': f'call_loc_{req_id}_{index}',
                    'title': 'external_directory',
                    'kind': 'read',
                    'rawInput': {
                        'filepath': str(target),
                        'parentDir': str(target.parent),
                    },
                })
        else:
            cmd = 'protected-file' if 'NATIVE_DENY' in text else 'fixture-command'
            request_permission(sid, {
                'toolCallId': f'call_cmd_{req_id}',
                'name': 'shell', 'title': cmd,
                'kind': 'execute',
                'rawInput': {
                    'command': cmd,
                    'cwd': str(pathlib.Path.cwd()),
                },
            })

    if current == 'DELEGATE_OPENCODE' and is_lead:
        log({'delegate': mcp_call(sid, 'deck_delegate', {
            'agent': 'apply-deep',
            'task': 'Perform fixture work',
            'acceptance': {'items': [{'id': 'A1', 'text': 'Return fixture result'}]},
        })})

    if current.startswith('CONTINUE_MIXED ') and is_lead:
        log({'continued': mcp_call(sid, 'deck_delegate', {
            'agent': 'apply-deep',
            'continueTaskId': current.split()[1],
            'task': 'Return second fixture report',
            'continuity': 'fresh',
        })})

    if current == 'BG_SHELL':
        send({
            'jsonrpc': '2.0',
            'method': 'session/update',
            'params': {
                'sessionId': sid,
                'update': {
                    'sessionUpdate': 'tool_call',
                    'toolCallId': f'call_bg_{req_id}',
                    'title': 'bash',
                    'kind': 'execute',
                    'status': 'in_progress',
                    'rawOutput': {'metadata': {'status': 'running', 'shellID': 'sh_bg_1'}},
                },
            },
        })

    report = 'Connected OpenCode ' + model
    send({
        'jsonrpc': '2.0',
        'method': 'session/update',
        'params': {
            'sessionId': sid,
            'update': {
                'sessionUpdate': 'agent_message_chunk',
                'content': {'type': 'text', 'text': report},
            },
        },
    })
    stop_reason = 'max_tokens' if current == 'MAX_TOKENS' else 'end_turn'
    send({'jsonrpc': '2.0', 'id': req_id, 'result': {'stopReason': stop_reason}})


def handle_steering(req_id, params):
    sid = params['sessionId']
    prompt = params.get('prompt', [])
    text = '\n'.join(b.get('text', '') for b in prompt if b.get('type') == 'text')
    log({
        'method': '_session/steering',
        'id': req_id,
        'sessionId': sid,
        'prompt': prompt,
        'text': text,
    })
    (root / 'steer-entered').write_text(str(req_id))
    if (root / 'steer-lost-ack').exists():
        return
    if (root / 'steer-hold').exists():
        deadline = time.monotonic() + 15
        while not (root / 'release-steer').exists() and time.monotonic() < deadline:
            time.sleep(.01)
    if (root / 'steer-reject-no-turn').exists():
        send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': 'noRunningTurn'}})
    elif (root / 'steer-reject-prompt-required').exists():
        send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': 'promptRequired'}})
    elif (root / 'steer-ambiguous').exists():
        send({'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': 'queued'}})
    else:
        reply = {'jsonrpc': '2.0', 'id': req_id, 'result': {'outcome': 'injected'}}
        send(reply)
        if (root / 'steer-duplicate').exists():
            send(reply)


def main():
    stage('acp-ready')
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        method = msg.get('method')
        req_id = msg.get('id')
        params = msg.get('params', {})

        if method is None and req_id is not None:
            with state_lock:
                pending_replies[req_id] = msg
                state_lock.notify_all()
            continue

        stage(f'RPC {method}')
        if method == 'initialize':
            agent_caps = {
                'mcpCapabilities': {'http': True},
                'promptCapabilities': {'image': True},
            }
            if not (root / 'no-session-close').exists():
                agent_caps['sessionCapabilities'] = {'close': {}}
            result = {
                'protocolVersion': 1,
                'agentCapabilities': agent_caps,
            }
            if (root / 'steering-false').exists():
                result['_meta'] = {'steering': {'supported': False}}
            elif not (root / 'no-steering').exists():
                result['_meta'] = {'steering': {'supported': True}}
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'result': result,
            })
        elif method in {'session/new', 'session/resume'} and (root / 'fail-start').exists():
            config = json.loads(os.environ.get('OPENCODE_CONFIG_CONTENT', '{}'))
            cbm = config.get('mcp', {}).get('servers', {}).get('deck-codebase-memory', {})
            runtime_dir = cbm.get('environment', {}).get('CBM_RUNTIME_DIR', '')
            if runtime_dir:
                (root / 'failed-tool-runtime').write_text(runtime_dir)
            sys.exit(1)
        elif method == 'session/new':
            mcp_servers = params.get('mcpServers', [])
            assert all(s.get('name') == 'deck' for s in mcp_servers), mcp_servers
            deck_url = next((s.get('url') for s in mcp_servers if s.get('name') == 'deck'), None)
            data = load_sessions()
            sid = f'ses_opaque_{len(data) + 1}'
            data[sid] = params['cwd']
            save_sessions(data)
            sessions_mcp[sid] = mcp_servers
            sessions_model[sid] = ALLOWED_MODELS[0]
            log({
                'method': 'session/new',
                'sessionId': sid,
                'pid': os.getpid(),
                'mcpServers': [s.get('name') for s in mcp_servers],
                'deckUrl': deck_url,
            })
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'result': {
                    'sessionId': sid,
                    'configOptions': config_options(sid),
                },
            })
        elif method == 'session/resume':
            if (root / 'stall-resume').exists():
                (root / 'stall-resume').rename(root / 'resume-entered')
                time.sleep(25)
            if (root / 'fail-resume-once').exists():
                (root / 'fail-resume-once').unlink()
                log({'method': 'session/resume-failed', 'pid': os.getpid()})
                sys.exit(1)
            sid = params['sessionId']
            data = load_sessions()
            if sid not in data:
                send({
                    'jsonrpc': '2.0',
                    'id': req_id,
                    'error': {'code': -32602, 'message': 'session not found'},
                })
                continue
            if data[sid] != params['cwd']:
                send({
                    'jsonrpc': '2.0',
                    'id': req_id,
                    'error': {'code': -32602, 'message': 'session directory mismatch'},
                })
                continue
            mcp_servers = params.get('mcpServers', [])
            assert all(s.get('name') == 'deck' for s in mcp_servers), mcp_servers
            deck_url = next((s.get('url') for s in mcp_servers if s.get('name') == 'deck'), None)
            sessions_mcp[sid] = mcp_servers
            sessions_model.setdefault(sid, ALLOWED_MODELS[0])
            log({
                'method': 'session/resume',
                'sessionId': sid,
                'pid': os.getpid(),
                'mcpServers': [s.get('name') for s in mcp_servers],
                'deckUrl': deck_url,
            })
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'result': {
                    'configOptions': config_options(sid),
                },
            })
        elif method == 'session/close':
            sid = params['sessionId']
            if (root / 'bad-close').is_file():
                kind = (root / 'bad-close').read_text()
                if kind == 'late-work':
                    send({'jsonrpc': '2.0', 'method': 'session/update',
                          'params': {'sessionId': sid, 'update': {'sessionUpdate': 'tool_call', 'toolCallId': 'late'}}})
                else:
                    send({'jsonrpc': '2.0', 'id': req_id, 'result': json.loads(kind)})
                    continue
            if (root / 'fail-close').exists():
                log({'method': 'session/close-failed', 'sessionId': sid, 'pid': os.getpid()})
                send({
                    'jsonrpc': '2.0',
                    'id': req_id,
                    'error': {'code': -32603, 'message': 'close failed'},
                })
                continue
            sessions_mcp.pop(sid, None)
            log({'method': 'session/close', 'sessionId': sid, 'pid': os.getpid()})
            send({'jsonrpc': '2.0', 'id': req_id, 'result': {}})
        elif method == 'session/set_config_option':
            sid = params['sessionId']
            cfg = params['configId']
            val = params['value']
            log({'method': 'session/set_config_option', 'sessionId': sid, 'configId': cfg, 'value': val})
            if cfg == 'mode' and val in json.loads(os.environ['OPENCODE_CONFIG_CONTENT'])['agents']:
                sessions_mode[sid] = 'build' if (root / 'wrong-mode').exists() else val
                send({'jsonrpc':'2.0', 'id':req_id, 'result':{'configOptions':config_options(sid)}})
            elif cfg == 'model' and val in ALLOWED_MODELS:
                sessions_model[sid] = val
                send({
                    'jsonrpc': '2.0',
                    'id': req_id,
                    'result': {'configOptions': config_options(sid)},
                })
            else:
                send({
                    'jsonrpc': '2.0',
                    'id': req_id,
                    'error': {'code': -32602, 'message': f'unsupported config option {cfg}={val}'},
                })
        elif method == 'session/prompt':
            threading.Thread(target=handle_prompt, args=(req_id, params), daemon=True).start()
        elif method == '_session/steering':
            threading.Thread(target=handle_steering, args=(req_id, params), daemon=True).start()
        elif method == 'session/cancel':
            if (root / 'abort-child-pid').exists():
                (root / 'abort-entered').touch()
        elif req_id is not None:
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'error': {'code': -32601, 'message': 'Method not found'},
            })


if __name__ == '__main__':
    main()
