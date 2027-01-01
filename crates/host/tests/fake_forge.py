#!/usr/bin/python3 -I
"""Private pipe fixture. Never print received values or assertion details."""
import json
import os
import pathlib
import subprocess
import sys
import time

# Private protocol-v2 frames with invocation-specific fields.
hello = {"v":2,"id":"d1","ok":True,"result":{"protocol":2,"version":"0.1.0","nonce":"n1","features":["config.get","config.set","enabled.set","run","status","work.inspect","work.create","cleanup.plan","cleanup.apply","issue.approve","work.resume"]}}
hello["result"]["features"].extend(["host.rebind","work.list","work.context","work.decide","issue.create"])
request1 = {"v":2,"id":"f1","cap":"00000000000000000000000000000000","op":"operation.get","args":{"key":"turn:w:initial","operation":"session.send"}}
request2 = dict(request1, id="f2")


def send(message):
    print(json.dumps(message), flush=True)


def receive():
    return json.loads(input())


assert sys.argv[1] == "rpc"
assert sys.argv[2::2] == ["--state-dir", "--project-id", "--project"]
state, project, root = sys.argv[3::2]
assert os.getcwd() == state and os.path.isabs(root)
mode = pathlib.Path("mode").read_text()
h = receive()
a = h["args"]
cap = a["cap"]
if mode == "tools":
    hello["result"]["nonce"] = a["nonce"]
    send(hello)
    req = receive()
    op, args = req["op"], req["args"]
    assert req["cap"] == cap and args["projectId"] == project == a["scope"]["project"]
    assert a["scope"]["mode"] == ("read" if op in ("work.list","work.context","work.inspect") else "work")
    with open("calls", "a") as log:
        print(json.dumps(args), file=log)
    reply = json.loads(pathlib.Path("reply").read_text())
    if reply == "lost":
        sys.exit()
    if isinstance(reply, str):
        send(dict(v=2,id=req["id"],ok=False,error=dict(code=reply,message=reply,
             retryable=reply=="BUSY",retryAfterMs=100,outcome="not_applied")))
    else:
        send(dict(v=2,id=req["id"],ok=True,result=reply))
    sys.exit()
if mode == "identity":
    pathlib.Path("host").write_text(a["hostId"])
    mode = "status"
if mode == "settings":
    hello["result"]["nonce"] = a["nonce"]
    send(hello)
    req = receive()
    op, args = req["op"], req["args"]
    assert req["cap"] == cap and args["projectId"] == project
    path = pathlib.Path("config")
    cfg = json.loads(path.read_text()) if path.exists() else dict(revision=0,enabled=False,config=None)
    reply = cfg
    owner = pathlib.Path("owner")
    if op == "config.get" and owner.exists() and owner.read_text() != a["hostId"]:
        send(dict(v=2,id=req["id"],ok=False,error=dict(code="UNAUTHORIZED",message="deck_host_changed",retryable=False,outcome="not_applied")))
        sys.exit()
    if op == "host.rebind":
        assert a["scope"]["mode"] == "work"
        receipt = pathlib.Path("rebind")
        if receipt.exists():
            assert json.loads(receipt.read_text()) == args
        else:
            assert args["previousHostId"] == owner.read_text()
            owner.write_text(a["hostId"])
            cfg.update(revision=cfg["revision"]+1,enabled=False)
            path.write_text(json.dumps(cfg))
            receipt.write_text(json.dumps(args))
            sys.exit()
    elif op == "run":
        with open("runs","a") as log:
            print(args["trigger"],file=log)
        if pathlib.Path("hang").exists():
            receive()
            sys.exit()
        reply = dict(runId="r",coalesced=False,partial=False,approved=0,assignedToViewer=0,examined=0,queued=0,started=0,blocked=0,actions=[])
        if args["trigger"] == "scheduled" and pathlib.Path("scan").exists():
            reply.update(json.loads(pathlib.Path("scan").read_text()))
    elif op == "work.decide":
        assert args["action"] == "wait" and a["scope"]["mode"] == "work"
        pathlib.Path("pending").write_text("")
        reply = {k:args[k] for k in ("workId","decisionId","action")}
    elif op == "work.list":
        ids = pathlib.Path("pending").read_text().split()
        import hashlib
        reply = dict(items=[dict(workId="w"+i,state="queued",number=1,title="",decisionId=i,decisionKind="initial",reason="",sessionId="",prUrl="") for i in ids],
                     fingerprint=hashlib.sha256(" ".join(sorted(ids)).encode()).hexdigest())
    elif op != "config.get":
        assert a["scope"]["mode"] == "work"
        assert args["expectedRevision"] == cfg["revision"]
        pathlib.Path(args["key"]).touch(exist_ok=False)
        interrupt = pathlib.Path("interrupt")
        stop = interrupt.read_text() if interrupt.exists() else ""
        if stop == "stale":
            send(dict(v=2,id=req["id"],ok=False,error=dict(code="STALE",message="STALE",retryable=False,outcome="not_applied")))
            sys.exit()
        cfg["revision"] += 1
        if op == "config.set":
            owner.write_text(a["hostId"])
            config = args["config"]
            assert not {"allowedUserIds","reviewers","expectedChecks","allowNoChecks","viewerLogin"} & config.keys()
            if cfg["config"]:
                assert config["future"] == {"advanced": True}
            config["future"] = {"advanced": True}
            cfg.update(config=config,enabled=False)
            reply = dict(revision=cfg["revision"],config=config,warnings=[])
            pathlib.Path("policy").write_text(str(a["scope"]["revision"]))
        else:
            assert op == "enabled.set"
            if stop == "before-enable":
                sys.exit()
            assert not args["enabled"] or str(a["scope"]["revision"]) == pathlib.Path("policy").read_text()
            cfg.update(enabled=args["enabled"])
            reply = dict(revision=cfg["revision"],enabled=cfg["enabled"])
        path.write_text(json.dumps(cfg))
        if stop == op:
            sys.exit()
    send(dict(v=2,id=req["id"],ok=True,result=reply))
    sys.exit()
if mode == "merge-env":
    assert os.environ["PATH"] == "/usr/bin:/bin"
    assert os.environ["DECK_FORGE_USER_PATH"] == "/test/hooks:/usr/bin:/bin"
    assert os.environ["SSH_AUTH_SOCK"] == "/test/agent"
    assert os.environ["GNUPGHOME"] == "/test/signing"
    mode = "status"
merge_env = {"DECK_FORGE_USER_PATH", "SSH_AUTH_SOCK", "GNUPGHOME"}
work = mode in ("lost", "recover")
assert a["scope"] == dict(project=project, mode="work" if work else "read", revision=1)
assert h["op"] == "hello" and h["v"] == a["min"] == a["max"] == 2
assert len(cap) >= 32 and cap != a["nonce"]
if work:
    assert os.environ["HOME"] == os.environ["PATH"] == state
    assert set(os.environ) - merge_env <= {"PATH","LC_CTYPE","HOME"}
else:
    assert set(os.environ) - merge_env <= {"PATH", "LC_CTYPE"}
for secret in (cap, "admin-sentinel", "launcher.json"):
    assert secret not in repr([sys.argv, dict(os.environ)])
if os.path.isdir("/proc/self/fd"):
    for fd in os.listdir("/proc/self/fd"):
        if int(fd) > 2:
            assert not os.path.exists("/proc/self/fd/" + fd)
print("forge-secret:" + cap, file=sys.stderr, flush=True)  # Must go to /dev/null.
hello["id"] = h["id"]
hello["result"]["nonce"] = a["nonce"]
hello["result"]["features"].append("future.operation")  # Newer releases may add features.
if mode == "hello-crash":
    sys.exit(1)
if mode == "late":
    time.sleep(5)
if mode == "version":
    hello["result"]["protocol"] = 99
if mode == "legacy":
    hello["v"] = hello["result"]["protocol"] = 1
if mode == "nonce":
    hello["result"]["nonce"] = "wrong"
if mode == "premature":
    # A response before Deck sends status cannot match any outstanding call.
    failure = dict(code="STORAGE", message="", retryable=False, outcome="not_applied")
    print(json.dumps(hello) + "\n" + json.dumps(dict(v=2, id="d2", ok=False, error=failure)), flush=True)
    if sys.stdin.readline():
        pathlib.Path("unexpected").touch()
    sys.exit()
send(hello)
s = receive()
assert s["id"] != h["id"] and s["op"] == ("run" if work else "status") and s["cap"] == cap
assert s["args"]["projectId"] == project
if work:
    assert s["args"]["trigger"] == "reconcile" and not s["args"]["dryRun"]
    args = json.loads(pathlib.Path("request").read_text())
    send(dict(v=2, id="f1", op="session.create", args=args, cap=cap))
    reply = receive()
    assert reply["ok"]
    if mode == "lost":
        os._exit(1)
    send(dict(v=2, id="f2", op="operation.get", args=dict(key=args["key"], operation="session.create"), cap=cap))
    record = receive()["result"]
    assert record["operation"] == "session.create" and record["state"] == "completed"
    assert record["result"] == reply["result"] and record["sessionId"] == reply["result"]["sessionId"]
    pathlib.Path("receipt").write_text(json.dumps(reply["result"]))
    send(dict(v=2, id=s["id"], ok=True, result=dict(runId="r", coalesced=False, partial=False,
         approved=0,assignedToViewer=0,examined=1, queued=0, started=0, blocked=0, actions=[])))
    sys.exit()
if mode == "read-create":
    send(dict(v=2, id="fcreate", op="session.create", cap=cap, args=json.loads(pathlib.Path("request").read_text())))
    assert receive()["error"]["code"] == "UNAUTHORIZED"
    mode = "status"
if mode == "stall":
    child = subprocess.Popen(["/bin/sleep", "60"])
    pathlib.Path("pids").write_text(f"{os.getpid()} {child.pid}")
    time.sleep(60)
if mode == "crash":
    os._exit(1)
if mode == "duplicate":
    print('{"v":2,"\\u0076":1,"id":"f1","op":"profiles.list","args":{},"cap":"' + cap + '"}', flush=True)
elif mode == "huge":
    print(" " * 1048577, flush=True)
elif mode == "deep":
    print("[" * 33 + "]" * 33, flush=True)
elif mode == "bad":
    print("{", flush=True)
elif mode == "budget":
    for i in range(1024):
        send(dict(request1, cap=cap, id=f"f{i}"))
        assert receive()["id"] == f"f{i}"
    send(dict(request1, cap=cap, id="f1024"))
elif mode == "window":
    print("\n".join(json.dumps(dict(r, cap=cap)) for r in (request1, request2)), flush=True)
elif mode == "extra":
    send(dict(request1, cap=cap, extra=True))
elif mode == "wrong":
    send(dict(request1, cap="x" * 64))
elif mode == "repeat":
    send(dict(request1, cap=cap))
    receive()
    send(dict(request1, cap=cap))
elif mode == "error":
    send(dict(v=2, id=s["id"], ok=False, error=dict(code="STORAGE", message=cap,
         retryable=False, outcome="not_applied")))
elif mode == "hello":
    send(hello)
elif mode in ("status", "leak"):

    space = dict(total=2, available=1)
    item = dict(id="w", path=cap if mode == "leak" else "untrusted", branch="b", target="main", state="ready",
                head="", target_oid="", ahead=0, behind=0, locked=False, changes=[],
                session=None, pr=None)
    send(dict(v=2, id=s["id"], ok=True, result=dict(health="ok", revision=1,
         counts=dict(worktrees=1), resources=dict(taken=0, busy=0, memory=space, disk=space), items=[item])))
elif mode == "normal":
    for req in (request1, request2):
        if "projectId" in req["args"]:
            req["args"]["projectId"] = project
        send(dict(req, cap=cap))
        assert receive()["error"]["code"] == "UNSUPPORTED"
    for op in ("session.create", "session.send", "session.get"):
        send(dict(v=2, id="f"+op, op=op, args={}, cap=cap))
        assert receive()["error"]["code"] == "UNSUPPORTED"

    def page(i, **args):
        send(dict(v=2, id="fp"+str(i), op="profiles.list", cap=cap, args=args))
        reply = receive()
        assert reply["id"] == "fp"+str(i)
        return reply

    assert page(1, projectId="foreign")["error"]["code"] == "UNAUTHORIZED"
    assert page(2, projectId=project, limit=101)["error"]["code"] == "INVALID"
    first = page(3, projectId=project, limit=1)["result"]
    last = page(4, projectId=project, cursor=first["nextCursor"])["result"]
    assert "nextCursor" not in last
    profiles = first["profiles"] + last["profiles"]
    assert [p["name"] for p in profiles] == ["A", "B"]
    for p in profiles:
        assert set(p) == {"name", "id", "revision", "available"}
        assert isinstance(p["available"], bool)
    space = dict(total=2, available=1)
    send(dict(v=2, id=s["id"], ok=True, result=dict(health="ok", revision=1,
         counts=dict(worktrees=0), resources=dict(taken=0, busy=0, memory=space, disk=space), items=[])))
else:
    raise AssertionError()
# A rejected envelope must never get a reply.
if sys.stdin.readline():
    pathlib.Path("unexpected").touch()
