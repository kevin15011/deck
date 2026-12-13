#!/usr/bin/env python3
"""Exercise a local Context Mode bundle with real Codex and a private Deck daemon."""
import argparse
import copy
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import time
import tomllib
from urllib.error import HTTPError

Host = runpy.run_path(str(Path(__file__).with_name("execution-continuity.py")))["Host"]
API = 7
ROUTE = "/api/tools/context-mode/runners/"
CACHE = Path("plugins/cache/context-mode/context-mode")
MARKET = Path(".tmp/marketplaces/context-mode")


def prepare(source, profile, bundle):
    # Copy only the plugin and the public catalog. Never copy credentials, user
    # settings, approvals, hook trust hashes, transcripts or Git metadata.
    installed = profile / CACHE / bundle.name
    shutil.copytree(bundle, installed, symlinks=True)
    catalog = source / MARKET
    if catalog.is_dir():
        shutil.copytree(catalog, profile / MARKET, symlinks=True,
                        ignore=shutil.ignore_patterns(".git", "node_modules"))
    node = shutil.which("node")
    assert node
    obsolete = profile / CACHE / "2.2.1"
    assert not obsolete.exists()
    config = f'''[marketplaces.context-mode]
source_type = "git"
source = "https://github.com/mksglu/context-mode.git"
[plugins."context-mode@context-mode"]
enabled = true
[mcp_servers.context-mode]
command = {json.dumps(node)}
args = [{json.dumps(str(obsolete / "server.mjs"))}, "--agent", "codex"]
default_tools_approval_mode = "approve"
omit_tools_from = ["deferred"]
[mcp_servers.context-mode.env]
CODEX_HOME = {json.dumps(str(profile))}
'''
    (profile / "config.toml").write_text(config)
    hooks = json.loads((installed / ".codex-plugin/hooks.json").read_text())
    for groups in hooks["hooks"].values():
        for group in groups:
            for hook in group["hooks"]:
                hook["command"] = f'"{node}" "{obsolete / "hook.mjs"}" --agent codex'
    assert len(hooks["hooks"]) == 4
    (profile / "hooks.json").write_text(json.dumps(hooks))
    return installed, tomllib.loads(config)["mcp_servers"]["context-mode"]


def private_host(root, binary, profile):
    host = Host(root, binary)
    codex = shutil.which("codex")
    assert codex
    host.cmd[-1] = codex
    host.env.update(CODEX_HOME=str(profile), PATH=os.environ["PATH"],
                    DISABLE_AUTOUPDATER="1", OPENCODE_DISABLE_AUTOUPDATE="1",
                    npm_config_offline="true", GIT_CONFIG_NOSYSTEM="1")
    return host


# A pre-existing native tool change can hold the UI gate during startup.
def change(host, action):
    for _ in range(50):
        try:
            return host.request(ROUTE + "codex", {"api": API, "action": action})
        except HTTPError as exc:
            failure = json.load(exc)
            if exc.code != 409 or failure.get("code") != "tool_busy":
                raise RuntimeError(failure) from exc
            time.sleep(.25)
    raise TimeoutError("Context Mode settings gate stayed busy")


def registration(profile):
    return tuple((path.stat().st_ino, path.read_bytes())
                 for path in (profile / "config.toml", profile / "hooks.json"))


def repair_external(host, profile, original):
    # A complete legacy setup is recognizable even when created outside Deck.
    # Neither startup nor an explicit Refresh may adopt it.
    for _ in range(2):
        report = change(host, "refresh")
        assert registration(profile) == original, "Unapproved registration rewrite"
        assert report["state"] == "stale" and not report["verified"], report["state"]
        assert "repair" in report["actions"] and "uninstall" not in report["actions"]
    report = change(host, "repair")
    assert "uninstall" not in report["actions"]
    assert "uninstall" not in host.request(ROUTE + "codex")["actions"]
    return report


def regression(root, binary, source, bundle, following_hook):
    # Simulate historical metadata on a copy. No downloaded or fabricated
    # release is reported as an actual 2.2.13 server.
    profile = root / ".codex"
    installed, expected = prepare(source, profile, bundle)
    fixture = installed.with_name("2.2.13")
    installed.rename(fixture)
    manifest = fixture / ".codex-plugin/plugin.json"
    data = json.loads(manifest.read_text())
    data["version"] = fixture.name
    manifest.write_text(json.dumps(data))
    hooks = profile / "hooks.json"
    config = profile / "config.toml"
    if following_hook:
        declarations = json.loads(hooks.read_text())
        declarations["hooks"]["PreToolUse"].append({
            "hooks": [{"type": "command", "command": "true"}]
        })
        hooks.write_text(json.dumps(declarations))
    initial = registration(profile)
    host = private_host(root, binary, profile)
    try:
        host.start()
        if following_hook:
            for action in ["refresh", "repair"]:
                report = change(host, action)
                assert report["state"] == "conflict", report["state"]
                assert initial == registration(profile)
            print("PASS preserved later hook positions through Refresh and Repair")
            return
        def await_entry(target):
            deadline = time.monotonic() + 40
            while time.monotonic() < deadline:
                current = tomllib.loads(config.read_text())["mcp_servers"]["context-mode"]
                if current == target and not any(json.loads(hooks.read_text())["hooks"].values()):
                    return
                time.sleep(.2)
            raise AssertionError("Automatic migration timed out")
        original = copy.deepcopy(expected)
        expected["args"][0] = str(fixture / "server.mjs")
        repair_external(host, profile, initial)
        await_entry(expected)
        host.stop()
        host.start()
        replacement = fixture.with_name("99.1.0")
        staged = root / "next"
        shutil.copytree(fixture, staged, symlinks=True)
        data["version"] = replacement.name
        (staged / ".codex-plugin/plugin.json").write_text(json.dumps(data))
        staged.rename(replacement)
        fixture.rename(root / "retired")
        original["args"][0] = str(replacement / "server.mjs")
        await_entry(original)
        assert "uninstall" not in host.request(ROUTE + "codex")["actions"]
        print("PASS one Repair for simulated 2.2.1 -> 2.2.13, automatic 99.1.0 after restart")
    finally:
        host.stop()


def exercise(root, binary, source, bundle):
    profile = root / ".codex"
    installed, expected = prepare(source, profile, bundle)
    initial = registration(profile)
    host = private_host(root, binary, profile)
    codex = host.cmd[-1]
    host.start()
    try:
        for runner in ("codex", "claude", "opencode", "agy"):
            report = host.request(ROUTE + runner)
            assert "refresh" in report["actions"]
            print(runner, report["state"], report["verified"], flush=True)
        report = repair_external(host, profile, initial)
        print("Repair", report["state"], report["hooks"], report["diagnostic"], flush=True)
        config = profile / "config.toml"
        hooks = profile / "hooks.json"
        expected["args"][0] = str(installed / "server.mjs")
        assert tomllib.loads(config.read_text())["mcp_servers"]["context-mode"] == expected
        assert not any(json.loads(hooks.read_text())["hooks"].values())
        snapshot = (config.read_bytes(), hooks.read_bytes())
        change(host, "refresh")
        assert snapshot == (config.read_bytes(), hooks.read_bytes())
        output = subprocess.check_output(
            [codex, "-c", 'marketplaces.context-mode.source_type="local"', "-c",
             "marketplaces.context-mode.source=" + json.dumps(str(profile / MARKET)),
             "mcp", "list", "--json"], env=host.env, cwd=root, timeout=25)
        servers = [s for s in json.loads(output)
                   if s["name"] == "context-mode" and s["enabled"]]
        assert len(servers) == 1 and servers[0]["transport"]["args"] == expected["args"]
        assert change(host, "disable")["desired"] == "disabled"
        host.stop()
        host.start()
        assert host.request(ROUTE + "codex")["desired"] == "disabled"
        assert change(host, "enable")["desired"] == "enabled"
        assert snapshot == (config.read_bytes(), hooks.read_bytes())
        print("PASS", bundle.name, "one server, preserved policy, no duplicate user hooks, restart")
    finally:
        host.stop()


def active_upgrade(root, binary):
    """Hold real Deck workers at a fixture protocol barrier during external drift."""
    host = Host(root, binary)
    script = root / 'codex'
    marker = "  if not member and text.startswith('CONTINUE_MIXED '):"
    extra = """  if not member and text=='CM launch and hold':
   ids=[tool('deck_delegate',{'agent':'apply-deep','task':f'Waiting-policy hold cm-{i}'})['taskId'] for i in range(3)]
   (root/'cm-tasks').write_text(json.dumps(ids))
   text='Waiting-policy hold cm-lead'
  if not member and text=='CM successor':
   with (root/'cm-successor').open('a') as record:record.write('once\\n')
"""
    body = script.read_text()
    assert body.count(marker) == 1
    script.write_text(body.replace(marker, extra + marker))
    (root / 'waiting-fixture').touch()
    cache = Path(host.env['CODEX_HOME']) / 'plugins/cache/context-mode/context-mode'
    initial = cache / '2.2.1'
    initial.mkdir(parents=True)
    (initial / 'server.mjs').write_text('// inactive fixture')
    keys = ['cm-lead', 'cm-0', 'cm-1', 'cm-2']
    try:
        host.start()
        host.request('/api/sessions', dict(api=7, id='continuity-probe', title='CM', approvals='relay', members={role: {'runnerId': 'codex', 'modelId': 'gpt-6.1-sol'} for role in ['lead', 'apply-deep']}))
        host.send('cm-active-lead', 'CM launch and hold', False)
        host.wait_for('cm-active-lead', lambda r: all(((root / ('ready-' + key)).exists() for key in keys)))
        host.send('cm-queued', 'CM successor', True)
        assert host.receipt('cm-queued')['phase'] == 'queued'
        initial.rename(cache / '2.2.13')
        assert change(host, 'disable')['desired'] == 'disabled'
        assert change(host, 'enable')['desired'] == 'enabled'
        change(host, 'refresh')
        assert host.receipt('cm-queued')['phase'] == 'queued'
        for key in keys[1:]:
            (root / ('release-' + key)).touch()
        ids = json.loads((root / 'cm-tasks').read_text())
        for _ in range(200):
            rows = host.request('/api/workspace')
            tasks = [t for t in rows.get('tasks', []) if t.get('id') in ids]
            if len(tasks) == 3 and all((t['attempts'][-1]['phase'] == 'completed' for t in tasks)):
                break
            time.sleep(0.05)
        else:
            raise AssertionError([t['attempts'][-1]['phase'] for t in tasks])
        assert all((len(t['attempts']) == 1 and t['attempts'][0]['report'] for t in tasks))
        (root / 'release-cm-lead').touch()
        first = host.wait_for('cm-active-lead', lambda r: r['phase'] == 'completed')
        second = host.wait_for('cm-queued', lambda r: r['phase'] == 'completed')
        assert first['thread'] == second['thread']
        assert (root / 'cm-successor').read_text().splitlines() == ['once']
        print('PASS 3 members and Lead finished, queued successor once')
    finally:
        for key in keys:
            (root / ('release-' + key)).touch()
        host.stop()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Python assertions are required")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/deck"))
    parser.add_argument("--codex-home", type=Path, default=Path.home() / ".codex")
    args = parser.parse_args()
    source = args.codex_home.resolve(strict=True)
    bundles = [d for d in (source / CACHE).iterdir() if d.is_dir()]
    if len(bundles) != 1:
        raise RuntimeError("Provide a fixture home with exactly one installed Context Mode release")
    with tempfile.TemporaryDirectory(prefix="deck-cm-") as tmp:
        exercise(Path(tmp), args.binary.resolve(strict=True), source, bundles[0])
    for following_hook in (True, False):
        with tempfile.TemporaryDirectory(prefix="deck-cm-") as tmp:
            regression(Path(tmp), args.binary.resolve(strict=True), source, bundles[0], following_hook)
    with tempfile.TemporaryDirectory(prefix="deck-cm-") as tmp:
        active_upgrade(Path(tmp), args.binary.resolve(strict=True))
