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
    print(json.dumps([{'type':'document', 'info':{'permissions':[
        {'action':'shell','resource':'protected*','effect':'deny'}
    ]}}]))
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


def request_permission(sid, tool_call):
    global serial
    with state_lock:
        serial += 1
        pid = f'perm_{serial}'
    send({
        'jsonrpc': '2.0',
        'id': pid,
        'method': 'session/request_permission',
        'params': {
            'sessionId': sid,
            'toolCall': tool_call,
            'options': [
                {'optionId': 'once', 'name': 'Allow once', 'kind': 'allow_once'},
                {'optionId': 'always', 'name': 'Allow always', 'kind': 'allow_always'},
                {'optionId': 'reject', 'name': 'Reject once', 'kind': 'reject_once'},
            ],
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
    log({'method': 'session/prompt', 'sessionId': sid, 'model': model, 'mode': role, 'id': req_id})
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
    send({'jsonrpc': '2.0', 'id': req_id, 'result': {'stopReason': 'end_turn'}})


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
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'result': {
                    'protocolVersion': 1,
                    'agentCapabilities': {
                        'mcpCapabilities': {'http': True},
                        'promptCapabilities': {'image': True},
                    },
                },
            })
        elif method in {'session/new', 'session/resume'} and (root / 'fail-start').exists():
            mcp_servers = params.get('mcpServers', [])
            if mcp_servers:
                cbm = next((s for s in mcp_servers if s.get('name') == 'deck-codebase-memory'), None)
                if cbm:
                    runtime_dir = next((e['value'] for e in cbm.get('env', []) if e.get('name') == 'CBM_RUNTIME_DIR'), '')
                    (root / 'failed-tool-runtime').write_text(runtime_dir)
            sys.exit(1)
        elif method == 'session/new':
            mcp_servers = params.get('mcpServers', [])
            data = load_sessions()
            sid = f'ses_opaque_{len(data) + 1}'
            data[sid] = params['cwd']
            save_sessions(data)
            sessions_mcp[sid] = mcp_servers
            sessions_model[sid] = ALLOWED_MODELS[0]
            log({'method': 'session/new', 'sessionId': sid, 'mcpServers': [s.get('name') for s in mcp_servers]})
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'result': {
                    'sessionId': sid,
                    'configOptions': config_options(sid),
                },
            })
        elif method == 'session/resume':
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
            sessions_mcp[sid] = params.get('mcpServers', [])
            sessions_model.setdefault(sid, ALLOWED_MODELS[0])
            log({'method': 'session/resume', 'sessionId': sid})
            send({
                'jsonrpc': '2.0',
                'id': req_id,
                'result': {
                    'configOptions': config_options(sid),
                },
            })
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
