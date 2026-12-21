#!/usr/bin/env python3
"""Check session recovery on a private HTTP daemon. Run after the Deck debug build."""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import urllib.request
import uuid

SESSION = "continuity-probe"
FIRST = "probe-first-message"
NEXT = "probe-next-message"
PARTIAL = "".join(f"{i}," for i in range(2048))
FIXTURE = Path("crates/host/tests/fake_session_native.py")
# Hold turn/start at a known delivery boundary. Only the private fixture is changed.
FAULT = """if (root/'lose-ack').exists():
   (root/'attempt-pid').write_text(str(os.getpid()))
   if (root/'partial').exists():
    result(v,{'turn':{'id':turn}})
    for index in range(2048):
     if index==256:
      out({'method':'hook/completed','params':{'threadId':thread,'turnId':None}})
     out({'method':'item/agentMessage/delta','params':{'threadId':thread,'turnId':turn,
         'itemId':'partial','delta':str(index)+','}})
   deadline=time.monotonic()+45
   while (root/'lose-ack').exists() and time.monotonic()<deadline:time.sleep(.01)
   sys.exit(0)"""


class Host:
    def __init__(self, root, binary, *, shared_fault=False):
        self.state = root / "state"
        self.project = root / "project"
        self.project.mkdir()
        native = root / "codex"
        marker = "if (root/'lose-ack').exists():sys.exit(0)"
        original = FIXTURE.read_text()
        assert original.count(marker) == 1
        if shared_fault:
            # The default fixture advertises a protocol predating turn/steer.
            original = original.replace("0.166.0", "0.177.3")
            original = original.replace("  " + marker, textwrap.indent(SHARED_FAULT, "  "))
        else:
            original = original.replace(marker, FAULT)
        native.write_text(original)
        native.chmod(0o700)
        self.env = dict(
            DECK_UPDATE_DISABLED="1",
            HOME=str(root), PATH=f"{Path(shutil.which('python3')).parent}:/usr/bin:/bin", LANG="C.UTF-8",
            XDG_STATE_HOME=str(root / "xdg"), XDG_CACHE_HOME=str(root / "cache"),
            XDG_CONFIG_HOME=str(root / "cfg"), CODEX_HOME=str(root / "native"),
        )
        self.cmd = [binary, "serve", "--foreground", "--no-open", "--project",
                    self.project, "--state-dir", self.state, "--codex", native]
        self.process = None
        self.previous = self.base = self.cookie = ""
        self.http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def request(self, path, body=None):
        headers = {"Origin": self.base, "Cookie": self.cookie}
        if body is not None:
            if not isinstance(body, str):
                body = json.dumps(body)
                headers["Content-Type"] = "application/json"
            body = body.encode()
        req = urllib.request.Request(self.base + path, data=body, headers=headers)
        with self.http.open(req, timeout=10) as response:
            if path == "/auth":
                self.cookie = response.headers["Set-Cookie"].split(";")[0]
                return
            return json.load(response)

    def start(self):
        self.process = subprocess.Popen(
            self.cmd, cwd=self.project, env=self.env,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        for _ in range(300):
            if self.process.poll() is not None:
                raise RuntimeError("Private daemon exited at startup")
            try:
                record = json.loads((self.state / "launcher.json").read_text())
                if record["admin"] != self.previous:
                    break
            except (OSError, ValueError):
                pass
            time.sleep(.05)
        else:
            raise TimeoutError("Private daemon startup")
        self.previous = record["admin"]
        self.base = "http://" + record["host"]
        self.cookie = ""
        assert self.base.startswith(("http://127.0.0.1:", "http://localhost:"))
        link = self.request("/launch", self.previous)["url"]
        self.request("/auth", link.split("#")[1])

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.send_signal(signal.SIGINT)
            try:
                self.process.wait(timeout=25)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
                raise

    def receipt(self, identity):
        rows = self.request("/api/workspace")["receipts"]
        return next(r for r in rows if r["id"] == identity)

    def wait_for(self, identity, predicate):
        for _ in range(350):
            r = self.receipt(identity)
            if predicate(r):
                return r
            if r["phase"] in ("failed", "cancelled", "completed"):
                break
            time.sleep(.05)
        raise AssertionError((identity, r["phase"], r["detail"][:260]))

    def send(self, identity, prompt, queue, session=SESSION):
        self.request("/api/commands", dict(api=7, id=identity, session=session,
                     prompt=prompt, queue=queue, mode="session_v1"))


def assert_collected(pid_file):
    try:
        os.kill(int(pid_file.read_text()), 0)
    except ProcessLookupError:
        return
    raise AssertionError("Previous native process is still running or was not reaped")


def exercise(root, binary, restart, partial):
    host = Host(root, binary)
    barrier = root / "lose-ack"
    try:
        host.start()
        host.request("/api/sessions", dict(
            api=7, id=SESSION, title=SESSION, approvals="relay",
            members={"lead": {"runnerId": "codex", "modelId": "gpt-6.1-sol"}},
        ))
        if partial:
            (root / "partial").touch()
        barrier.touch()
        host.send(FIRST, "First unrepeated marker", False)
        pid_file = root / "attempt-pid"
        host.wait_for(FIRST, lambda r: pid_file.exists() and (not partial or r["text"] == PARTIAL))
        host.send(NEXT, "Second exact marker", True)
        assert host.receipt(NEXT)["phase"] == "queued"
        if restart:
            host.stop()
            # Keep the fault barrier closed until the original host has
            # collected its child. PID liveness also catches an unreaped exit.
            assert_collected(pid_file)
        barrier.unlink()
        if restart:
            host.start()
        lost = host.wait_for(FIRST, lambda r: r["phase"] == "failed")
        assert lost["dispatch_ms"] and not lost.get("cancel_requested")
        assert bool(lost.get("acknowledgment_ms")) == partial
        assert lost["text"] == (PARTIAL if partial else "")
        done = host.wait_for(NEXT, lambda r: r["phase"] == "completed")
        assert done["thread"] == lost["thread"] and done["thread"]
        assert host.receipt(FIRST)["attempt"] == lost["attempt"] != done["attempt"]
        assert done["text"] == "Connected reply"
        assert_collected(pid_file)
        records = map(json.loads, (root / "wire").read_text().splitlines())
        frames = [r["params"]["input"][0]["text"] for r in records if r["method"] == "turn/start"]
        assert len(frames) == 2
        assert "First unrepeated marker" in frames[0] and "Second exact marker" in frames[1]
        issue = lost["executionIssue"]["kind"]
        assert issue == ("interrupted" if restart else "transport"), issue
        print(f"PASS restart={restart} partial={len(lost['text'])} same_thread=true "
              f"dispatches={len(frames)} issue={issue}", flush=True)
    finally:
        barrier.unlink(missing_ok=True)
        host.stop()


# Injected inside the fixture's turn/start handler. Keep the shared reader
# running while the second route cannot finish writing its steering message.
SHARED_FAULT = """
if (root/'hold').exists():
    import fcntl, select
    def delta(tag, route, index):
        out({'method':'item/agentMessage/delta', 'params':{
            'threadId':route[1], 'turnId':route[2], 'itemId':tag, 'delta':tag+str(index)+','}})
    tag = 'alpha' if 'MarkerALPHA' in str(p['input']) else 'beta'
    route = [os.getpid(), p['threadId'], turn]
    (root/tag).write_text(json.dumps(route))
    if tag == 'beta':
        assert fcntl.fcntl(0, fcntl.F_SETPIPE_SZ, 4096) < 15500
    result(v, {'turn':{'id':turn}})
    for index in range(512):
        delta(tag, route, index)
    if tag == 'alpha':
        continue
    # This pipe stays unread. Its first bytes prove the writer is in flight.
    assert select.select([0], [], [], 15)[0]
    sibling = json.loads((root/'alpha').read_text())
    for index in range(512, 2048):
        delta('alpha', sibling, index)
        delta('beta', route, index)
    if (root/'malformed').exists():
        print('{', flush=True)
    sys.exit(0)
"""


def shared_failure(root, binary, malformed):
    host = Host(root, binary, shared_fault=True)
    hold = root / "hold"
    tags = ("alpha", "beta")
    if malformed:
        (root / "malformed").touch()
    try:
        host.start()
        for tag in tags:
            host.request("/api/sessions", dict(
                api=7, id="probe-" + tag, title=tag, approvals="relay",
                members={"lead": {"runnerId": "codex", "modelId": "gpt-6.1-sol"}},
            ))
        hold.touch()
        routes = {}
        attempts = {}
        for tag in tags:
            key = "first-" + tag
            host.send(key, "Marker" + tag.upper(), False, "probe-" + tag)
            prefix = "".join(f"{tag}{i}," for i in range(512))
            attempts[tag] = host.wait_for(key, lambda r: r["text"] == prefix)["attempt"]
            routes[tag] = json.loads((root / tag).read_text())
        pid, thread, turn = routes["beta"]
        assert routes["alpha"][0] == pid and routes["alpha"][1] != thread
        host.send(NEXT, "NextAfterFault", True, "probe-beta")
        assert host.receipt(NEXT)["phase"] == "queued"
        hold.unlink()
        host.request("/api/commands/first-beta/steering", dict(
            id=str(uuid.uuid4()), session="probe-beta", threadId=thread,
            expectedTurnId=turn, text="X" * 15500,
        ))
        for tag in tags:
            host.wait_for("first-" + tag, lambda r: r["phase"] == "failed")
        done = host.wait_for(NEXT, lambda r: r["phase"] == "completed")
        assert done["thread"] == thread and done["text"] == "Connected reply"
        host.stop()
        host.start()
        for tag in tags:
            saved = host.receipt("first-" + tag)
            assert saved["attempt"] == attempts[tag] and saved["phase"] == "failed"
            assert saved["thread"] == routes[tag][1] and not saved.get("cancel_requested")
            if tag == "beta":
                assert [s["state"] for s in saved["steering"]] == ["uncertain"]
            expected = "".join(f"{tag}{i}," for i in range(2048))
            assert saved["text"] == expected, (tag, len(saved["text"]), len(expected))
        assert host.receipt(NEXT)["attempt"] == done["attempt"]
        wire = map(json.loads, (root / "wire").read_text().splitlines())
        starts = [v["params"]["threadId"] for v in wire if v["method"] == "turn/start"]
        assert starts == [routes["alpha"][1], thread, thread]
        print(f"PASS shared fault malformed={malformed} preserved both replies and successor", flush=True)
    finally:
        host.stop()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("This check requires Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?", default=Path("target/debug/deck"))
    binary = parser.parse_args().binary.resolve(strict=True)
    if sys.platform == "linux":
        for malformed in (False, True):
            with tempfile.TemporaryDirectory(prefix="shared-") as temp:
                shared_failure(Path(temp), binary, malformed)
    for partial in (False, True):
        for restart in (False, True):
            with tempfile.TemporaryDirectory(prefix="h2d-") as temp:
                exercise(Path(temp), binary, restart, partial)
