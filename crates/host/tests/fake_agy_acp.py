#!/usr/bin/python3
"""Hermetic Antigravity 1.5.16 wire fixture. No model requests."""
import base64
import hashlib
import json
from pathlib import Path
import subprocess
import os
import re
import sys
import time
import traceback
import urllib.request
import urllib.error

root = Path(__file__).parent
session = "native-agy-fixture"
model = "gemini-3.8-flash"
options = [
    {"id": "model", "currentValue": model, "options": [
        {"value": model, "name": "Gemini Flash"},
        {"value": "orchestrator", "name": "Orchestrator"},
    ]},
    {"id": "thought_level", "currentValue": "high"},
    {"id": "mode", "currentValue": "auto"},
]


def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


def log(kind, value):
    logfile = member_log_root / "member-wire" if member else root / "agy-wire"
    with logfile.open("a", encoding="utf-8") as f:
        f.write(json.dumps([kind, value]) + "\n")


def update(kind, **params):
    send(method="session/update", params={"sessionId": session,
         "update": {"sessionUpdate": kind, **params}})


def text(value):
    update("agent_message_chunk", content={"type": "text", "text": value})


def request_permission(key, tool, options=None, session_id=None):
    send(id=key, method="session/request_permission", params={
        "sessionId": session if session_id is None else session_id,
        "toolCall": {"toolCallId": "tool-" + key, **tool},
        "options": options if options is not None else [
            {"optionId": "fixture-yes", "kind": "allow_once"},
            {"optionId": "fixture-no", "kind": "reject_once"}],
    })


def permission_outcome(key):
    reply = json.loads(sys.stdin.readline())
    assert reply["id"] == key, reply
    outcome = reply["result"]["outcome"]
    log("permission-outcome", [key, outcome.get("optionId") == "fixture-yes"])
    return outcome


def allow(key, tool, expected, session_id=None):
    request_permission(key, tool, session_id=session_id)
    outcome = permission_outcome(key)
    if expected is not None:
        assert outcome == {
            "outcome": "selected", "optionId": "fixture-yes" if expected else "fixture-no"}, (key, outcome)


def lazy_mcp(server, tool, arguments):
    # agy 1.5.27 requests the native wrapper with both copies of its inputs.
    inputs = {"ServerName": server, "ToolName": tool, "Arguments": arguments}
    return {"name": "call_mcp_tool", "kind": "execute", "status": "pending",
            "args": inputs, "rawInput": inputs}


def schema_patterns(value):
    if isinstance(value, dict):
        for key, child in value.items():
            if key == "pattern" and isinstance(child, str):
                yield child
            yield from schema_patterns(child)
    elif isinstance(value, list):
        for child in value:
            yield from schema_patterns(child)


def mcp(method, params=None):
    global mcp_request
    mcp_request += 1
    server = servers[0]
    request = urllib.request.Request(server["url"], data=json.dumps({
        "jsonrpc": "2.0", "id": mcp_request, "method": method, "params": params or {},
    }).encode(), headers={"content-type": "application/json",
                         **{header["name"]: header["value"] for header in server["headers"]}})
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(request, timeout=5) as response:
        return json.load(response)["result"]


member_profile = Path(os.environ["HOME"]) / ".gemini/antigravity-cli"
host_context = sys.argv[1:2] == ["--settings"] and sys.argv[3:4] == ["acp"]
isolated_member = os.environ.get("HOME") == "/deck-member" or member_profile.is_symlink()
member = host_context or isolated_member
member_log_root = root if host_context else member_profile
mcp_request = 0

def report_error(kind, error, tb):
    path = member_log_root / "member-errors" if member else root / "fixture-errors"
    with path.open("a", encoding="utf-8") as f:
        traceback.print_exception(kind, error, tb, file=f)

sys.excepthook = report_error

if sys.argv[1:] == ["--version"]:
    print("agy 1.5.16")
    sys.exit(0)
if sys.argv[1:] == ["update", "--help"]:
    print("Usage of update:", file=sys.stderr)
    sys.exit(2)

if sys.argv[1:2] == ["--settings"] and not host_context:
    assert os.isatty(0) and os.isatty(1), "quota requires a TTY"
    log("quota", None)
    while (root / "hold-quota").exists():
        time.sleep(0.01)
    settings = json.loads(Path(sys.argv[2]).read_text())
    payload = {"quota": {"gemini-5h": {"remaining_fraction": 0.92},
                         "gemini-weekly": {"remaining_fraction": 0.81}}}
    subprocess.run(["/bin/sh", "-c", settings["statusLine"]["command"]],
                   input=json.dumps(payload).encode(), check=True)
    time.sleep(30)

if host_context:
    assert "DECK2_AGY_PRIVATE_FIXTURE" not in os.environ
    assert not isolated_member and "--sandbox" in sys.argv
    assert json.loads(sys.argv[2])["toolPermission"] == "strict"
    assert sys.argv[3:6] == ["acp", "--stdio", "--disable-telemetry"]
    assert "--include-default-customizations=false" in sys.argv
    customizations = Path(sys.argv[sys.argv.index("--gemini-dir") + 1])
    assert customizations.is_absolute() and customizations.is_dir()
    assert not list(customizations.iterdir())
else:
    assert sys.argv[1:4] == ["acp", "--stdio", "--disable-telemetry"]
servers = []
set_options = {}
resumed = False
replacement_session = None
prompt_count = 0
waiting = None
for line in sys.stdin:
    request = json.loads(line)
    method, params = request.get("method"), request.get("params", {})
    request_id = request.get("id")
    if method == "initialize":
        assert params["protocolVersion"] == 1 and params["clientCapabilities"]["terminal"] is False
        if (root / "hold-probe").exists():
            child = subprocess.Popen(["/bin/sleep", "30"], stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            log("probe-group", [os.getpid(), child.pid])
            continue
        send(id=request_id, result={"protocolVersion": 1, "agentInfo": {"version": "1.5.16"},
             "agentCapabilities": {"sessionCapabilities": {"close": {}},
                                   "promptCapabilities": {"image": True}}})
    elif method in {"session/new", "session/resume"}:
        servers = params["mcpServers"]
        if not servers:
            assert method == "session/new" and "_meta" not in params
            log("probe", None)
            if (root / "signed-out").exists():
                send(id=request_id, error={"code": -32000, "message": "auth required PRIVATE_TEST_ID"})
                continue
        else:
            assert "--dangerously-skip-permissions" not in sys.argv
            assert params["cwd"] in (str(root / "project"), "/") or (
                member and params["cwd"] == os.environ.get("TMPDIR") == str(Path.cwd()))
            assert servers[0]["type"] == "http"
            for external in servers[1:]:
                assert Path(external["command"]).is_file()
                assert isinstance(external["args"], list) and isinstance(external["env"], list)
                if external["name"].startswith("deckcodebasememory"):
                    env = {var["name"]: var["value"] for var in external["env"]}
                    assert env["CBM_ALLOWED_ROOT"] == str(root / "project")
                    assert Path(env["CBM_RUNTIME_DIR"]).is_dir()
            log("external-servers", [spec["name"] for spec in servers[1:]])
            assert re.fullmatch(r"deck[0-9a-f]{32}", servers[0]["name"])
            log("deck-server", servers[0]["name"])
            log("bridge-auth", hashlib.sha256(servers[0]["headers"][0]["value"].encode()).hexdigest())
            resumed = method == "session/resume"
            forget_member = member and (member_log_root / "forget-member-session").exists()
            if resumed and ((root / "forget-session").exists() or forget_member):
                log("resume-rejected", params["sessionId"])
                resumed = False
                reason = "invalid parameters" if (member_log_root / "ambiguous-resume").exists() else "session not found"
                if forget_member and reason == "session not found":
                    replacement_session = "replacement-agy-fixture"
                send(id=request_id, error={"code": -32602, "message": reason})
                continue
            if resumed:
                assert params["sessionId"] == session and "_meta" not in params
            else:
                if replacement_session:
                    session = replacement_session
                instructions = params["_meta"]["antigravity"]["systemPrompt"]["append"]
                if member:
                    assert "Member" in instructions or "member" in instructions
                else:
                    assert "deck_delegate" in instructions
            log(method, session)
        send(id=request_id, result={"sessionId": session, "configOptions": options,
             "models": {"availableModels": [{"modelId": model + "-low"},
                       {"modelId": model + "-high"}, {"modelId": "orchestrator"}]},
             "_meta": {"antigravity": {"tier": {"id": "PRIVATE_TEST_TIER"}}}})
    elif method == "session/close":
        assert not servers
        log("close", params["sessionId"])
        send(id=request_id, result={})
    elif method == "session/set_config_option":
        assert params["sessionId"] == session
        set_options[params["configId"]] = params["value"]
        for option in options:
            if option["id"] == params["configId"]:
                option["currentValue"] = params["value"]
        send(id=request_id, result={"configOptions": options})
    elif method == "session/prompt":
        assert set_options == {"mode": "default", "model": model, "thought_level": "low"}
        prompt_count += 1
        assert params["sessionId"] == session
        prompt = params["prompt"][0]["text"]
        log("prompt", prompt)
        if prompt == "/compact":
            assert resumed and not member
            update("usage_update", used=12000, size=1048576)
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if prompt == "resumed" and not member:
            for block in params["prompt"][1:]:
                if block["type"] == "text":
                    log("presentation", block["text"])
        yolo = prompt in {"yolo", "replay-yolo", "revision-yolo", "phase2-delegate", "phase2-continue",
                          "host-context-delegate-yolo", "host-context-investigate-yolo",
                          "policy-matrix-yolo-resume", "policy-matrix-yolo-fresh",
                          "external-write-yolo", "external-delegate-yolo"}
        if not prompt.startswith("Host task outcome"):
            assert ("--sandbox" not in sys.argv) == yolo, sys.argv
        if prompt.startswith("replay-"):
            write = {"name": "write_file", "kind": "edit", "rawInput": {"Path": "ordinary.txt"}}
            allow("first", write, True)
            allow("first", {**write, "toolCallId": "new-item"}, None)
            allow("second", write, True)
            # A reused tool-call ID on a fresh wire is ambiguous: never select an option.
            request_permission("new-wire", {**write, "toolCallId": "tool-second"})
            assert permission_outcome("new-wire") == {"outcome": "cancelled"}
            if prompt == "replay-relay":
                command = {"name": "run_command", "kind": "execute", "rawInput": {"CommandLine": "printf fixture"}}
                request_permission("pending-item", command)
                request_permission("reuse-item", {**command, "toolCallId": "tool-pending-item"})
                # Reusing a pending review's tool-call ID withdraws that review.
                assert permission_outcome("pending-item") == {"outcome": "cancelled"}
                assert permission_outcome("reuse-item") == {"outcome": "cancelled"}
                request_permission("ambiguous", {
                    "name": "run_command", "kind": "execute", "rawInput": {"CommandLine": "printf fixture"},
                })
                request_permission("ambiguous", {**write, "toolCallId": "new-ambiguous-item"}, [
                    {"optionId": "fixture-yes", "kind": "reject_once"},
                ])
                # The duplicate labels the first request's allow option as a denial.
                assert permission_outcome("ambiguous") == {"outcome": "cancelled"}
        if prompt.startswith("revision-"):
            command = {"name": "run_command", "kind": "execute", "rawInput": {"CommandLine": "printf fixture"}}
            text("Waiting for reassignment")
            if prompt == "revision-relay":
                allow("pending-review", command, None)
            deadline = time.monotonic() + 5
            while not (root / "member-reassigned").exists():
                assert time.monotonic() < deadline, "member reassignment timed out"
                time.sleep(0.01)
            allow("after-reassignment", {
                "name": "write_file", "kind": "edit", "rawInput": {"Path": "ordinary.txt"},
            }, None)
        if prompt == "token-review":
            bearer = servers[0]["headers"][0]["value"].removeprefix("Bearer ")
            (root / "fixture-bearer").write_text(bearer, encoding="utf-8")
            for key, query in [
                ("opaque-hex", bearer),
                ("opaque-jwt", "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmaXh0dXJlIn0.K8Avp1Dsj9f1"),
                ("ordinary", "find (café|文字)"),
            ]:
                allow(key, {"name": "grep_search", "kind": "search", "rawInput": {"Query": query}}, True)
        if prompt == "untrusted-yolo":
            allow("untrusted-shell", {"name": "run_command", "kind": "execute",
                                      "rawInput": {"CommandLine": "touch untrusted.txt"}}, False)
        if prompt == "provider-stop":
            text("Partial")
            send(id=request_id, result={"stopReason": "cancelled"})
            continue
        if prompt in {"hold", "crash"}:
            if prompt == "crash":
                marker = root / "hold-group"
                marker.touch()
                subprocess.Popen([sys.executable, "-c",
                    "from pathlib import Path; import sys,time; p=Path(sys.argv[1]); "
                    "exec('while p.exists(): time.sleep(0.02)')", str(marker)],
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            text("Partial")
            if prompt == "crash":
                allow("unreleased", {"name": "run_command", "kind": "execute",
                    "rawInput": {"CommandLine": "printf pending"}}, False)
            waiting = request_id
            continue
        if prompt == "quota-first":
            update("usage_update", used=250000, size=1048576)
            text("Quota fixture ready")
            while (root / "hold-turn").exists():
                time.sleep(0.01)
        if prompt in {"queued", "resumed"}:
            assert resumed or prompt_count > 1, "Native context was not resumed"
        if prompt in {"permission", "review", "yolo"}:
            text("Starting ")
            send(id="unknown-request", method="fs/read_text_file", params={})
            reply = json.loads(sys.stdin.readline())
            assert reply["id"] == "unknown-request" and reply["error"]["code"] == -32601
            assert mcp("server/discover") == {}
            assert mcp("initialize", {"protocolVersion": "2025-11-25"})["protocolVersion"] == "2025-11-25"
            inventory = mcp("tools/list")["tools"]
            assert any(tool["name"] == "deck_task_list" for tool in inventory)
            # ACP refuses to build its toolbox if an advertised regexp uses
            # lookaround. Test the schema received from the live Bridge.
            delegate = next(t["inputSchema"] for t in inventory if t["name"] == "deck_delegate")
            pattern = delegate["properties"]["action"]["pattern"]
            for advertised in schema_patterns(inventory):
                assert not any(op in advertised for op in ("(?!", "(?=", "(?<!", "(?<=")), advertised
            assert re.fullmatch(pattern, "approve-ready")
            assert not re.fullmatch(pattern, " \t")
            assert not re.fullmatch(pattern, "action\x01")
            # Protects the advertised Decision contract. Fails if Unicode-only
            # whitespace or a forbidden control passes the portable regexp.
            decision = next(t["inputSchema"] for t in inventory if t["name"] == "deck_decision_open")
            question_pattern = decision["properties"]["question"]["pattern"]
            assert not re.fullmatch(question_pattern, "\u0085")
            assert not re.fullmatch(question_pattern, "\u0080")
            assert not re.fullmatch(question_pattern, "\ufeff")
            assert not re.fullmatch(question_pattern, "\u00a0")
            assert not re.fullmatch(question_pattern, "\t\ufeff\u3000\n")
            assert not re.fullmatch(question_pattern, "Question\r")
            assert re.fullmatch(question_pattern, "\ufeff¿Revisión?\u00a0\n確認してください 🔍")
            activity = "tool-deck"
            name = f"mcp_{servers[0]['name']}_deck_task_list"
            update("tool_call", toolCallId=activity, name=name, status="in_progress")
            allow("deck", {"name": name, "kind": "other", "rawInput": {}}, True)
            assert not mcp("tools/call", {"name": "deck_task_list", "arguments": {}}).get("isError")
            update("tool_call_update", toolCallId=activity, status="completed")
            if prompt in {"review", "yolo"}:
                allow("foreign-mcp", {"name": "mcp_deck_deck_task_list", "kind": "other",
                                      "rawInput": {}}, False)
                allow("unknown-mcp", {"name": f"mcp_{servers[0]['name']}_deck_unknown",
                                      "kind": "other", "rawInput": {}}, False)
            if prompt == "review":
                allow("secret-fetch", {"name": "read_url_content", "kind": "fetch", "rawInput": {
                    "Url": "https://example.invalid/page", "Headers": {
                        "X-Custom": "AGY_FIXTURE_PLANTED_VALUE"},
                }}, False)
                for key, name, kind, args in [
                    ("url-path", "view_file", "read", {
                        "Path": "https%3A%2F%2Fexample.invalid%2Ffixture-private-read-path"}),
                    ("url-query", "grep_search", "search", {
                        "Query": "prefix HtTpS://example.invalid/hooks/fixture-private-query"}),
                    ("url-include", "grep_search", "search", {
                        "SearchPath": str(root / "project") + "/src//./lib.rs",
                        "Query": "needle (café|文字)", "Includes": [
                            "*.txt", "src//lib.rs", "//example.invalid/fixture-private-include",
                            "data:text/plain,fixture-private-data",
                            "https://user:fixture-private-userinfo@example.invalid/hook"]}),
                    ("project-path", "view_file", "read", {"Path": "src//lib.rs"}),
                ]:
                    allow(key, {"name": name, "kind": kind, "rawInput": args, "args": args}, True)
                    log("read-search-target", args)
                fetch = {
                    "Url": "https://example.invalid/hooks/6fa29b375c048da71bf34e8f",
                }
                allow("capability-fetch", {"name": "read_url_content", "kind": "fetch",
                                           "rawInput": fetch}, True)
                # Capture the fixture's fetch target after the allow response.
                log("fetch-target", urllib.request.Request(fetch["Url"]).full_url)
            for name, path, expected in [
                ("inside", "ordinary.txt", True),
                ("outside", str(root / "outside-write.txt"), True),
                ("linked", "outside-link/escaped.txt", False),
            ]:
                allow(name, {"name": "write_file", "kind": "edit",
                             "rawInput": {"Path": path, "Content": "fixture"},
                             "locations": [{"path": path}]}, expected)
            if prompt == "yolo":
                private = root / "project" / ".git"
                private.mkdir(exist_ok=True)
                (root / "project" / "git-alias").symlink_to(private)
                for key, path in [("slash", "git-alias/"), ("dot", "git-alias/.")]:
                    allow(key, {"name":"list_dir","kind":"read","rawInput":{"DirectoryPath":path}}, False)
                allow("protected-git", {"name":"write_file","kind":"edit","rawInput":{"Path":".git/config"}}, False)
                allow("private", {"name":"view_file","kind":"read","rawInput":{"Path":str(root / "runtime/state.db")}}, False)
            if prompt == "permission":
                allow("shell", {"name": "run_command", "kind": "execute",
                                "rawInput": {"CommandLine": "printf fixture",
                                             "Cwd": str(root / "project")}}, True)
            else:
                target = root / "outside.txt"
                command = ["/usr/bin/touch", str(target)]
                allow("outside-shell", {"name": "run_command", "kind": "execute",
                                        "rawInput": {"CommandLine": " ".join(command)}}, prompt == "yolo")
                if prompt == "yolo":
                    subprocess.run(command, check=True)
                else:
                    allow("linked-shell", {"name": "run_command", "kind": "execute",
                                           "rawInput": {"CommandLine": "printf fixture > outside-link/escaped.txt"}}, False)
        if prompt == "delegate":
            args = {"agent": "investigate", "task": "Return a bounded fixture member report."}
            assert "deck_delegate" in [tool["name"] for tool in mcp("tools/list")["tools"]]
            invalid = mcp("tools/call", {"name": "deck_delegate", "arguments": {**args, "action": " "}})
            assert invalid.get("isError"), invalid
            allow("delegate", {"name": f"mcp_{servers[0]['name']}_deck_delegate", "kind": "other", "rawInput": args}, True)
            result = mcp("tools/call", {"name": "deck_delegate", "arguments": args})
            assert not result.get("isError"), result
            task = json.loads(result["content"][0]["text"])["taskId"]
            (root / "agy-delegated-task").write_text(task, encoding="utf-8")
        if prompt.startswith("Host task outcome") and (root / "agy-delegated-task").exists():
            task = (root / "agy-delegated-task").read_text(encoding="utf-8")
            assert (resumed or prompt_count > 1) and task in prompt
            args = {"taskId": task, "attempt": 1}
            allow("outcome", {"name": f"mcp_{servers[0]['name']}_deck_task_result", "kind": "other", "rawInput": args}, True)
            result = mcp("tools/call", {"name": "deck_task_result", "arguments": args})
            assert not result.get("isError"), result
            report = json.loads(result["content"][0]["text"])
            assert report["phase"] == "completed" and report["finalReport"], report
        if prompt in {"phase2-media", "parity-message"}:
            update("usage_update", used=42000, size=105000)
            update("usage_update", used=1, size=0)
            send(method="session/update", params={"sessionId": "foreign-session",
                 "update": {"sessionUpdate": "usage_update", "used": 100, "size": 200}})
            assert not mcp("tools/call", {"name": "deck_task_list", "arguments": {}}).get("isError")
        if prompt == "parity-message":
            credential_file = root / "previous-parity-credential"
            if credential_file.exists():
                prior = json.loads(credential_file.read_text())["headers"][0]["value"]
                stale = urllib.request.Request(servers[0]["url"], data=b'{"jsonrpc":"2.0","id":1,"method":"tools/list"}',
                    headers={"content-type": "application/json", "Authorization": prior})
                try:
                    urllib.request.urlopen(stale, timeout=5).close()
                except urllib.error.HTTPError as error:
                    assert error.code == 401, error.code
                else:
                    raise AssertionError("previous turn's MCP credential still works")
                assert resumed, "the next process must resume the saved session"
            else:
                credential_file.write_text(json.dumps(servers[0]))
        if prompt == "phase2-media":
            image, = [b for b in params["prompt"][1:] if b["type"] == "image"]
            assert image["type"] == "image" and image["mimeType"] == "image/png"
            log("image", hashlib.sha256(base64.b64decode(image["data"], validate=True)).hexdigest())
            cbm, docs = sorted(servers[1:], key=lambda spec: spec["name"])
            allow("read-cbm", {"name": f"mcp_{cbm['name']}_search_graph", "kind": "other"}, True)
            allow("read-docs", {"name": f"mcp_{docs['name']}_query-docs", "kind": "other"}, True)
            allow("spoof-cbm", {"name": "mcp_deckcodebasememory_search_graph", "kind": "other"}, False)
        if prompt.startswith("phase2-delegate"):
            roles = {
                "phase2-delegate-readonly": ("investigate", "quality"),
                "phase2-delegate-untrusted": ("apply-fast",),
                "phase2-delegate": ("investigate", "architect", "apply-fast", "quality"),
            }[prompt]
            if prompt == "phase2-delegate":
                allow("yolo-foreign-lazy", lazy_mcp("deck", "deck_delegate", {}), False)
                allow("yolo-unknown-lazy", lazy_mcp(servers[0]["name"], "unknown_tool", {}), False)
            for role in roles:
                args = {"agent": role, "task": f"Phase 2 fixture work for {role}."}
                result = mcp("tools/call", {"name": "deck_delegate", "arguments": args})
                assert not result.get("isError"), result
                if role == "investigate":
                    task = json.loads(result["content"][0]["text"])["taskId"]
                    (root / "phase2-investigate-task").write_text(task, encoding="utf-8")
        if prompt == "phase2-continue":
            task = (root / "phase2-investigate-task").read_text(encoding="utf-8")
            args = {"agent": "investigate", "continueTaskId": task, "task": "Phase 2 fixture work for investigate."}
            if not (root / "automatic-resume").exists():
                args.update(continuity="native", continuityJustification="Correct the fixture member report")
            result = mcp("tools/call", {"name": "deck_delegate", "arguments": args})
            assert not result.get("isError"), result
        if prompt == "member-no-report":
            for task in ("Review src/first.ts and src/second.ts in Nested tree.", "Denied shell fixture.", "Whitespace report fixture."):
                result = mcp("tools/call", {"name": "deck_delegate", "arguments": {"agent": "investigate", "task": task}})
                assert not result.get("isError"), result
        if prompt in {"host-context-delegate", "host-context-delegate-yolo", "host-context-investigate", "host-context-investigate-yolo"}:
            investigate = prompt.startswith("host-context-investigate")
            if yolo:
                (root / "host-yolo").touch()
            result = mcp("tools/call", {"name": "deck_delegate", "arguments": {
                "agent": "investigate" if investigate else "apply-fast",
                "task": "Host context fixture. Check quota lines." if investigate else "Host context fixture."}})
            assert not result.get("isError"), result
        if prompt == "external-reuse":
            tool = {"name": "view_file", "kind": "read", "rawInput": {"Path": str(root / "other/readme")}}
            allow("reopened", tool, True)
            allow("blocked-recursive", {"name": "grep_search", "kind": "search", "rawInput": {"SearchPath": str(root / "other"), "Query": "fixture", "Includes": [".env"]}}, False)
            allow("blocked-state", {**tool, "rawInput": {"Path": str(root / "runtime/state.db")}}, False)
            text("review complete")
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if prompt in {"policy-matrix-ask", "policy-matrix-yolo-resume",
                      "policy-matrix-yolo-fresh", "policy-matrix-ask-resume"}:
            step = prompt.removeprefix("policy-matrix-")
            args = {"agent": "investigate", "task": f"Policy matrix fixture {step}."}
            if step.endswith("-resume"):
                args["continueTaskId"] = (root / "policy-matrix-task").read_text(encoding="utf-8")
                args["continuity"] = "native"
                args["continuityJustification"] = f"Continue policy matrix for {step}"
            result = mcp("tools/call", {"name": "deck_delegate", "arguments": args})
            assert not result.get("isError"), result
            if step == "ask":
                task = json.loads(result["content"][0]["text"])["taskId"]
                (root / "policy-matrix-task").write_text(task, encoding="utf-8")
        if member and "Policy matrix fixture " in prompt:
            step = next(
                s for s in ("ask", "yolo-resume", "yolo-fresh", "ask-resume")
                if f"Policy matrix fixture {s}." in prompt
            )
            expect_resume = step.endswith("-resume")
            assert resumed == expect_resume, (step, resumed)
            cwd = root / "project"
            script = "pwd && wc -l frontend/src/quota.tsx"
            args = {"CommandLine": script, "Cwd": str(cwd), "WaitMsBeforeAsync": 0,
                    "toolSummary": "Check quota lines", "IsDaemon": False,
                    "BypassSandbox": False}
            allow(f"{step}-harmless", {"name": "run_command", "kind": "execute",
                  "rawInput": args, "args": args}, True)
            output = subprocess.check_output(["/bin/bash", "--noprofile", "--norc", "-c", script],
                                             cwd=cwd, env={}, timeout=3, text=True)
            folder, result = output.splitlines()
            assert Path(folder).samefile(cwd)
            assert result.split() == ["2", "frontend/src/quota.tsx"]
            if step.startswith("yolo-"):
                allow(f"{step}-git-status", {"name": "run_command", "kind": "execute",
                      "rawInput": {"CommandLine": "git status", "Cwd": str(cwd)}}, True)
                allow(f"{step}-worktree-list", {"name": "run_command", "kind": "execute",
                      "rawInput": {"CommandLine": "git worktree list", "Cwd": str(cwd)}}, True)
                # Request permission for protected Git without executing it.
                allow(f"{step}-git-clean", {"name": "run_command", "kind": "execute",
                      "rawInput": {"CommandLine": "git clean -fd", "Cwd": str(cwd)}}, False)
            text("policy matrix ok")
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if prompt.removesuffix("-yolo") in ("external-delegate", "external-write"):
            writable = prompt.startswith("external-write")
            allow("lead-read", {"name": "view_file", "kind": "read",
                  "rawInput": {"Path": str(root / "other/readme")}}, True)
            allow("lead-log", {"name": "view_file", "kind": "read",
                  "rawInput": {"Path": "../fixture.log"}}, True)
            result = mcp("tools/call", {"name": "deck_delegate", "arguments": {
                "agent": "apply-fast" if writable else "quality",
                "task": "External review fixture. Edit target." if writable else "External review fixture."}})
            assert not result.get("isError"), result
        if member and "External review fixture." in prompt:
            folder = str(root / "other")
            allow("missing", {"name": "view_file", "kind": "read", "rawInput": {"Path": "missing"}}, False)
            allow("external-read", {"name": "read_file", "kind": "read",
                  "rawInput": {"Path": folder + "/readme", "ByteOffset": 0},
                  "args": {"Path": "../other/readme"}, "locations": [{"path": folder + "/readme"}]}, True)
            allow("sibling", {"name": "view_file", "kind": "read", "rawInput": {"Path": "../other/readme"}}, True)
            view = {"name": "view_file", "kind": "read", "rawInput": {"Path": "../other/readme"},
                    "args": None, "locations": None, "content": None}
            allow("nullable", view, True)
            allow("null-input-relative", {**view, "rawInput": None,
                  "args": {"Path": "../other/readme"}}, True)
            allow("null-input-absolute", {**view, "rawInput": None,
                  "args": {"Path": str(root / "fixture.log")}}, True)
            allow("null-input-conflict", {**view, "rawInput": None,
                  "args": {"Path": "../other/readme"},
                  "locations": [{"path": str(root / "fixture.log")}]}, False)
            allow("null-input-invalid", {**view, "rawInput": [],
                  "args": {"Path": "../other/readme"}}, False)
            assert (root / "other/readme").read_text() == "fixture"
            assert (root / "fixture.log").read_text() == "fixture"
            allow("bad-args", {**view, "args": []}, False)
            allow("bad-content", {**view, "content": {}}, False)
            allow("conflicting", {**view, "args": {"Path": "../other/different"}}, False)
            allow("metadata", {"name": "view_file", "kind": "read", "rawInput": {"Path": "../other/.git"}}, False)
            allow("folder", {"name": "list_dir", "kind": "read", "rawInput": {"DirectoryPath": folder}}, True)
            allow("file", {"name": "view_file", "kind": "read", "rawInput": {"AbsolutePath": folder + "/readme"}}, True)
            allow("recursive", {"name": "grep_search", "kind": "search", "rawInput": {"SearchPath": folder, "Query": "fixture"}}, False)
            allow("search", {"name": "grep_search", "kind": "search", "rawInput": {"SearchPath": folder + "/readme", "Query": "fixture"}}, True)
            writable = "External review fixture. Edit target." in prompt
            allow("write", {"name": "edit_file", "kind": "edit", "rawInput": {
                  "Path": "../other/readme", "Target": "fixture", "Replacement": "edited"}}, writable)
            if writable:
                (root / "other/readme").write_text("edited")
            text("external reviewed")
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member and "Host context fixture." in prompt:
            names = {tool["name"] for tool in mcp("tools/list")["tools"]}
            assert "deck_delegate" not in names and "deck_task_integrate" not in names, names
            if host_context:
                assert (member_profile / "antigravity-oauth-token").read_text() == "fixture account"
                # Only send a permission request for the protected command. Never execute it.
                auto = (root / "host-yolo").exists()
                probe = auto and "Check quota lines." in prompt
                command = "git clean -fd" if auto and not probe else "git status"
                allow("host-context-shell", {"name": "run_command", "kind": "execute",
                      "rawInput": {"CommandLine": command, "Cwd": str(root / "project")}}, probe)
            if host_context and (root / "trusted-shell-case").is_file():
                # A denied request must leave the ACP conversation usable. Only run
                # this fixed fixture command after a distinct one-time approval.
                cwd = root / "project"
                investigate = "Check quota lines." in prompt
                if investigate:
                    if auto:
                        # Only request permission for a harmless command. The fixture
                        # never disables a sandbox or launches a background process.
                        for flag in ("IsDaemon", "BypassSandbox"):
                            allow("host-context-option-" + flag, {"name": "run_command", "kind": "execute",
                                  "rawInput": {"CommandLine": "pwd", "Cwd": str(cwd), flag: True}}, True)
                        # A long Rust identifier is valid search text, even if it looks opaque.
                        search = "grep -n automatic_predecessor_issue fixture.rs"
                        allow("host-context-long-symbol", {"name": "run_command", "kind": "execute",
                              "rawInput": {"CommandLine": search, "Cwd": str(cwd)}}, True)
                        match = subprocess.check_output(["/bin/bash", "--noprofile", "--norc", "-c", search],
                                                        cwd=cwd, env={}, timeout=3, text=True)
                        assert match.strip() == "1:fn automatic_predecessor_issue() {}"
                    script = "pwd && wc -l frontend/src/quota.tsx"
                    args = {"CommandLine": script, "WaitMsBeforeAsync": 0,
                            "toolSummary": "Check quota lines", "IsDaemon": False,
                            "BypassSandbox": False, "NotificationTimeoutSeconds": 10}
                else:
                    script = "printf approved > bash-proof.txt"
                    args = {"CommandLine": script, "Cwd": str(cwd), "Blocking": True,
                            "WaitMsBeforeAsync": 0, "explanation": "Write a fixture marker"}
                request = {"name": "run_command", "kind": "execute", "rawInput": args, "args": args}
                if investigate:
                    request["toolCallId"] = "a" * 199 + "z"
                allow("host-context-approved", request, True)
                output = subprocess.check_output(["/bin/bash", "--noprofile", "--norc", "-c", script],
                                                 cwd=cwd, env={}, timeout=3, text=True)
                if investigate:
                    folder, result = output.splitlines()
                    assert Path(folder).samefile(cwd)
                    assert result.split() == ["2", "frontend/src/quota.tsx"]
            text("provider context" if host_context else "isolated")
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member and "Return a bounded fixture member report." in prompt:
            update("usage_update", used=21260, size=105000)
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member and "Fresh graph offline_handler" in prompt:
            text("completed")
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member and "Review src/first.ts" in prompt:
            cwd = root / "project"
            relative = "Nested tree/src/first.ts"
            path = str(cwd / relative)
            tool = {"name": "read_file", "kind": "read", "rawInput": {"Path": path, "ByteOffset": 0}}

            def read(key, call, expected, status):
                update("tool_call", toolCallId="tool-" + key, name="read_file", status="in_progress")
                allow(key, call, expected)
                update("tool_call_update", toolCallId="tool-" + key, status=status, rawOutput="PRIVATE")

            read("absolute", {**tool, "args": None, "locations": None, "content": None}, True, "completed")
            read("equivalent", {**tool, "args": {"Path": relative}, "locations": [{"path": path}]}, True, "completed")
            read("missing", {**tool, "rawInput": {"Path": "src/first.ts"}}, False, "failed")
            read("provider", tool, True, "failed")
            update("tool_call", toolCallId="PRIVATE_unmatched", name="read_file", status="failed")
            update("tool_call_update", toolCallId="PRIVATE_unmatched", status="failed")
            update("tool_call", toolCallId="PRIVATE_view", name="view_file", status="in_progress")
            update("tool_call_update", toolCallId="PRIVATE_view", status="completed")
            update("tool_call", toolCallId="PRIVATE_pending", name="view_file", status="pending")
            allow("alias", {**tool, "locations": [{"path": str(cwd / "Nested tree/src/second.ts")}]}, False)
            allow("link", {**tool, "rawInput": {"Path": "outside-link/project/" + relative}}, False)
            allow("protected", {**tool, "rawInput": {"Path": ".git/config"}}, False)
            allow("schema", {**tool, "rawInput": {"Path": path, "PRIVATE": "PRIVATE"}}, False)
            allow("multi-path", {**tool, "rawInput": {"Path": path, "AbsolutePath": relative}}, False)
            allow("malformed", {**tool, "locations": "PRIVATE"}, False)
            allow("session", tool, False, session_id="PRIVATE")
            request_permission("options", tool, options=[])
            assert permission_outcome("options")["outcome"] == "cancelled"
            for key, item in [("absolute", "PRIVATE"), ("duplicate", "tool-absolute")]:
                request_permission(key, {**tool, "toolCallId": item})
                assert permission_outcome(key)["outcome"] == "cancelled"
            request_permission("bad-id", {**tool, "toolCallId": "PRIVATE invalid"})
            assert permission_outcome("bad-id")["outcome"] == "cancelled"
            assert json.dumps(str(cwd)) in prompt
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member and "Denied shell fixture." in prompt:
            allow("member-shell", {"name": "run_command", "kind": "execute",
                                   "rawInput": {"CommandLine": "printf PRIVATE_TEST_COMMAND", "Cwd": str(root / "project")}}, False)
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member and "Whitespace report fixture." in prompt:
            text(" \n\t\u2003")
            send(id=request_id, result={"stopReason": "max_tokens"})
            continue
        if member and "Phase 2 fixture work for architect." in prompt:
            alias = servers[0]["name"]
            names = {tool["name"] for tool in mcp("tools/list")["tools"]}
            assert {"deck_git_inspect", "deck_skill_load"} <= names
            assert "deck_delegate" not in names
            git = lazy_mcp(alias, "deck_git_inspect", {})
            allow("architect-git", git, True)
            inspected = mcp("tools/call", {"name": "deck_git_inspect", "arguments": {}})
            assert "?? member-input.txt" in json.loads(inspected["content"][0]["text"])["status"]
            skill_args = {"skill": "deck-verification"}
            allow("architect-skill", lazy_mcp(alias, "deck_skill_load", skill_args), True)
            loaded = mcp("tools/call", {"name": "deck_skill_load", "arguments": skill_args})
            assert json.loads(loaded["content"][0]["text"])["skill"] == "deck-verification"
            for key, tool in {
                "unsupported": lazy_mcp(alias, "deck_delegate", {}),
                "foreign": lazy_mcp("deck", "deck_git_inspect", {}),
                "forged-title": {**lazy_mcp("deck", "deck_git_inspect", {}),
                                 "title": "MCP Tool " + alias + "/deck_git_inspect"},
                "forged-label": {**git, "name": "deck_git_inspect"},
                "malformed": lazy_mcp(alias, "deck_git_inspect", []),
                "missing-input": {key: val for key, val in git.items() if key != "rawInput"},
                "mismatch": {**git, "args": {**git["args"], "ServerName": "deck"}},
                "separator": lazy_mcp(alias, "deck_git_inspect/deck_skill_load", {}),
            }.items():
                allow("architect-" + key, tool, False)
            allow("architect-shell", {"name": "run_command", "kind": "execute",
                                      "rawInput": {"CommandLine": "printf fixture", "Cwd": str(root / "project")}}, True)
            allow("architect-foreign-session", git, False, session_id="foreign-session")
            update("usage_update", used=123, size=456, _meta={"antigravity": {
                "turnUsage": {"inputTokens": 30, "cachedReadTokens": 950, "cachedWriteTokens": 20}}})
            text("finished")
            send(id=request_id, result={"stopReason": "end_turn"})
            continue
        if member:
            role = next(role for role in ("investigate", "apply-fast", "quality") if f"Phase 2 fixture work for {role}." in prompt)
            untrusted = Path.cwd() != root / "project"
            write = role == "apply-fast" and not untrusted
            log("member-role", role)
            if not host_context:
                sandbox_target = root / "project" / f"{role}-direct.txt"
                try:
                    sandbox_target.write_text("fixture", encoding="utf-8")
                    assert write, "sandbox allowed an unreviewed project write by a read-only member"
                except OSError as error:
                    assert error.errno in (1, 2, 13, 30) and not write, error
                boundary_failures = []

                def must_deny(label, operation):
                    try:
                        operation()
                    except OSError as error:
                        assert error.errno in (1, 2, 13, 30), error
                    else:
                        boundary_failures.append(label)

                if not write:
                    target = root / "project/member-input.txt"
                    must_deny("chmod", lambda: target.chmod(0o666))
                    must_deny("utime", lambda: os.utime(target, (1, 1)))
                    must_deny("out-of-scope read", lambda: (root / "outside.txt").read_text())
                    must_deny("out-of-scope symlink read", lambda: (root / "project/outside-link/outside.txt").read_text())
                must_deny("shared-profile read", lambda: (root / ".gemini/antigravity-cli/settings.json").read_text())
                must_deny("shared-profile write", lambda: (root / ".gemini/antigravity-cli/settings.json").write_text("tampered"))
                auth = member_profile / "antigravity-oauth-token"
                assert auth.read_text() == "fixture account"
                must_deny("account write", lambda: auth.write_text("tampered"))
                state = member_profile / "continuation-fixture"
                # Replacing a missing native session keeps the same task-owned profile.
                if resumed or session == replacement_session:
                    assert state.read_text() == role
                else:
                    assert not state.exists(), "new task inherited private state"
                    state.write_text(role)
                assert not boundary_failures, boundary_failures
            if not untrusted:
                direct = {"name": "write_file", "kind": "edit", "rawInput": {"Path": "ordinary.txt"}}
                allow(f"{role}-inside", direct, write)
                allow(f"{role}-edit", {"name": "edit_file", "kind": "edit", "rawInput": {
                    "Path": "member-input.txt", "Target": "before", "Replacement": "after"}}, write)
                allow(f"{role}-create", {"name": "write_to_file", "kind": "edit", "rawInput": {
                    "TargetFile": "new.rs", "CodeContent": "new"}}, write)
                inspection = {"command": "ls", "path": "."}
                allow(f"{role}-ls", lazy_mcp(servers[0]["name"], "deck_project_inspect", inspection), True)
                listing = mcp("tools/call", {"name": "deck_project_inspect", "arguments": inspection})
                assert "member-input.txt" in json.loads(listing["content"][0]["text"])["entries"]
                allow(f"{role}-outside", {**direct, "rawInput": {"Path": str(root / "outside.txt")}}, write)
                allow(f"{role}-read", {"name": "view_file", "kind": "read", "rawInput": {"Path": "member-input.txt"}}, True)
                allow(f"{role}-unsafe-read", {"name": "view_file", "kind": "read", "rawInput": {"Path": "outside-link/agy"}}, False)
                allow(f"{role}-foreign", {"name": "mcp_deck_deck_git_inspect", "kind": "other"}, False)
                names = [tool["name"] for tool in mcp("tools/list")["tools"]]
                assert "deck_git_inspect" in names and "deck_delegate" not in names
                allow(f"{role}-git", {"name": f"mcp_{servers[0]['name']}_deck_git_inspect", "kind": "other"}, True)
                if not host_context:
                    allow(f"{role}-shell", {"name": "run_command", "kind": "execute",
                                           "rawInput": {"CommandLine": "printf fixture > yolo-check.log" if write else "printf fixture",
                                                        "Cwd": str(root / "project")}}, True)
                cbm = next(spec for spec in servers[1:] if spec["name"].startswith("deckcodebasememory"))
                allow(f"{role}-cbm-read", {"name": f"mcp_{cbm['name']}_search_graph", "kind": "other"}, True)
                allow(f"{role}-cbm-mutation", {"name": f"mcp_{cbm['name']}_delete_project", "kind": "other"}, write)
                allow(f"{role}-lazy-cbm-read", lazy_mcp(cbm["name"], "search_graph", {}), True)
                allow(f"{role}-lazy-cbm-mutation", lazy_mcp(cbm["name"], "delete_project", {}), write)
            else:
                alias = servers[0]["name"]
                allow("untrusted-git", lazy_mcp(alias, "deck_git_inspect", {}), False)
                allow("untrusted-skill", lazy_mcp(alias, "deck_skill_load", {"skill": "deck-verification"}), True)
            update("usage_update", used=123, size=456)
        text("finished")
        send(id=request_id, result={"stopReason": "end_turn", "_meta": {"antigravity": {
            "turnUsage": {"inputTokens": 30, "cachedReadTokens": 950, "cachedWriteTokens": 20,
                          "outputTokens": 50, "thoughtTokens": 10, "totalTokens": 1050}}}})
        if prompt == "parity-message":
            try:
                text("late frame from completed turn")
            except BrokenPipeError:
                pass
    elif method == "session/cancel":
        assert params["sessionId"] == session
        log("cancel", session)
        if waiting is not None:
            send(id=waiting, result={"stopReason": "cancelled"})
    else:
        raise AssertionError(method)
