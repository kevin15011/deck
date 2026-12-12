#!/usr/bin/env python3
"""Check session recovery on a private HTTP daemon. Run after the Deck debug build."""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time
import urllib.request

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
    def __init__(self, root, binary):
        self.state = root / "state"
        self.project = root / "project"
        self.project.mkdir()
        native = root / "codex"
        marker = "if (root/'lose-ack').exists():sys.exit(0)"
        original = FIXTURE.read_text()
        assert original.count(marker) == 1
        native.write_text(original.replace(marker, FAULT))
        native.chmod(0o700)
        self.env = dict(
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

    def send(self, identity, prompt, queue):
        self.request("/api/commands", dict(api=7, id=identity, session=SESSION,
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


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("This check requires Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?", default=Path("target/debug/deck"))
    binary = parser.parse_args().binary.resolve(strict=True)
    for partial in (False, True):
        for restart in (False, True):
            with tempfile.TemporaryDirectory(prefix="h2d-") as temp:
                exercise(Path(temp), binary, restart, partial)
