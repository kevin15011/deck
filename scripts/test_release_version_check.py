import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


CHECK = Path(__file__).with_name("release_version_check.py").resolve()


class ReleaseVersionCheckTests(unittest.TestCase):
    def setUp(self):
        repo = tempfile.TemporaryDirectory()
        self.addCleanup(repo.cleanup)
        self.repo = Path(repo.name)
        self.manifest = self.repo / "crates/host/Cargo.toml"
        self.manifest.parent.mkdir(parents=True)
        self.event = self.repo / "event.json"
        self.git("init", "--quiet", "--initial-branch=main", "--object-format=sha1")

    def git(self, *args, input=None):
        result = subprocess.run(
            ["git", "-c", "user.name=Release Test", "-c",
             "user.email=release@example.invalid", *args],
            cwd=self.repo, input=input, capture_output=True, text=True, check=True,
        )
        return result.stdout.strip()

    def write_version(self, version):
        self.manifest.write_text(f'[package]\nversion = "{version}"\n', encoding="utf-8")

    def record_version(self, version, parent=None):
        self.write_version(version)
        self.git("add", "--", "crates/host/Cargo.toml")
        tree = self.git("write-tree")
        parents = ["-p", parent] if parent else []
        revision = self.git("commit-tree", tree, *parents, input=f"Version {version}\n")
        self.git("update-ref", "refs/heads/main", revision)
        return revision

    def check(self, ref="refs/heads/main", before=None):
        env = {**os.environ, "GITHUB_REF": ref, "GITHUB_REF_NAME": ref.split("/", 2)[-1]}
        env.pop("GITHUB_EVENT_PATH", None)
        if before is not None:
            self.event.write_text(json.dumps({"before": before}), encoding="utf-8")
            env["GITHUB_EVENT_PATH"] = str(self.event)
        return subprocess.run(
            [sys.executable, str(CHECK)], cwd=self.repo, env=env,
            capture_output=True, text=True,
        )

    def assert_plan(self, result, version, increased):
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip().split(), [f"v{version}", increased])

    def test_numeric_version_comparison(self):
        for previous, current, expected in [
            ("2.1.2", "2.1.3", "true"),
            ("2.1.9", "2.1.10", "true"),
            ("2.1.3", "2.2.0", "true"),
            ("2.1.3", "2.1.3", "false"),
            ("2.1.3", "2.1.2", "false"),
            ("1.0.0", "2.0.0", "true"),
        ]:
            with self.subTest(previous=previous, current=current):
                before = self.record_version(previous)
                self.write_version(current)
                self.assert_plan(self.check(before=before), current, expected)

    def test_invalid_current_version(self):
        for version in ("2.1.0-alpha", "1.0.0", "02.1.3", "2.01.3", "2.1.03"):
            with self.subTest(version=version):
                self.write_version(version)
                self.assertNotEqual(self.check(before="0" * 40).returncode, 0)

    def test_invalid_previous_version(self):
        self.write_version("2.1.3")
        for version in ("2.1.0-alpha", "02.1.3", "2.01.3", "2.1.03"):
            with self.subTest(version=version):
                before = self.record_version(version)
                self.write_version("2.1.3")
                self.assertNotEqual(self.check(before=before).returncode, 0)

    def test_invalid_before_sha(self):
        self.write_version("2.1.3")
        for before in ("g" * 40, "a" * 39, "A" * 40, 123):
            with self.subTest(before=before):
                self.assertNotEqual(self.check(before=before).returncode, 0)

    def test_unavailable_before_commit_fails(self):
        self.write_version("2.1.3")
        self.assertNotEqual(self.check(before="a" * 40).returncode, 0)

    def test_all_zero_before_skips_release(self):
        self.write_version("2.1.3")
        self.assert_plan(self.check(before="0" * 40), "2.1.3", "false")

    def test_rerun_uses_original_boundary_after_main_moves(self):
        before = self.record_version("2.1.2")
        pushed = self.record_version("2.1.3", parent=before)
        main_tip = self.record_version("2.1.4", parent=pushed)
        self.git("switch", "--detach", pushed)
        self.assertEqual(self.git("rev-parse", "main"), main_tip)
        self.assert_plan(self.check(before=before), "2.1.3", "true")

    def test_matching_tag_needs_no_push_payload(self):
        self.write_version("2.1.3")
        self.assert_plan(self.check(ref="refs/tags/v2.1.3"), "2.1.3", "false")

    def test_mismatched_tag_fails(self):
        self.write_version("2.1.3")
        self.assertNotEqual(self.check(ref="refs/tags/v2.1.2").returncode, 0)


if __name__ == "__main__":
    unittest.main()
