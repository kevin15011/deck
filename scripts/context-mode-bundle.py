#!/usr/bin/env python3
"""Opt-in smoke test for trusted local Context Mode bundles on Linux.

Runs copied vendor code with temporary homes. This is not a sandbox or a test
of the runner's trust and delivery policy. No plugin installation is performed.
"""
import argparse
import asyncio
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile


async def mcp(node, bundle, agent, env):
    process = await asyncio.create_subprocess_exec(
        node, bundle / "server.mjs", "--agent", agent, env=env, cwd=bundle.parent,
        start_new_session=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, limit=2**20)

    async def request(method, params, number=None):
        message = dict(jsonrpc="2.0", method=method, params=params)
        if number is not None:
            message["id"] = number
        process.stdin.write(json.dumps(message).encode() + b"\n")
        await process.stdin.drain()
        while number is not None:
            line = await process.stdout.readline()
            if not line:
                raise RuntimeError(f"Server closed during {method}")
            response = json.loads(line)
            if response.get("id") == number:
                return response["result"]

    try:
        async with asyncio.timeout(25):
            hello = await request("initialize", dict(
                protocolVersion="2025-11-25", capabilities={},
                clientInfo=dict(name="deck-bundle-check", version="1.0.0")), 1)
            await request("notifications/initialized", {})
            tools = (await request("tools/list", {}, 2))["tools"]
            names = {tool["name"] for tool in tools}
            assert len(names) == len(tools)
            assert {"ctx_search", "ctx_execute", "ctx_index", "ctx_stats"} <= names
            stats = await request("tools/call", dict(name="ctx_stats", arguments={}), 3)
            assert not stats.get("isError") and stats["content"]
            print("MCP", hello["serverInfo"]["version"], len(names), "tools, ctx_stats OK")
    finally:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        await process.wait()


def exercise(source, agent, node):
    with tempfile.TemporaryDirectory(prefix="deck-bundle-") as tmp:
        root = Path(tmp)
        bundle = shutil.copytree(source, root / "plugin", symlinks=True)
        env = dict(HOME=tmp, TMPDIR=tmp, PATH=os.environ["PATH"], LANG="C.UTF-8",
                   CODEX_HOME=str(root / ".codex"), CLAUDE_CONFIG_DIR=str(root / ".claude"),
                   CONTEXT_MODE_DATA_DIR=str(root / "data"), npm_config_offline="true")
        print(agent, source.name, flush=True)
        asyncio.run(mcp(node, bundle, agent, env))
        manifest = ".codex-plugin/hooks.json" if agent == "codex" else "hooks/claude-code.json"
        hooks = json.loads((bundle / manifest).read_text())["hooks"]
        for event in ("SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse"):
            handlers = [h for group in hooks[event] for h in group["hooks"]
                        if "hook.mjs" in h["command"]]
            assert len(handlers) == 1, event
            payload = dict(hook_event_name=event, session_id="deck-temporary-session",
                           cwd=tmp, source="startup", prompt="Test", tool_name="Bash",
                           tool_input={"command": "pwd"}, tool_response={"stdout": tmp},
                           tool_use_id="deck-probe-1")
            result = subprocess.run(
                [node, bundle / "hook.mjs", "--agent", agent], cwd=tmp, env=env,
                input=json.dumps(payload), text=True, capture_output=True, timeout=12, check=True)
            print(event, "one declaration, direct invocation OK, output length", len(result.stdout))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", choices=["codex", "claude-code"])
    parser.add_argument("trusted_bundle", type=Path, nargs="+")
    args = parser.parse_args()
    node = shutil.which("node")
    if not node or not __debug__:
        parser.error("Node and Python assertions are required")
    for path in args.trusted_bundle:
        exercise(path.resolve(strict=True), args.agent, node)
