import importlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import uuid

import release_publication as pub

mac = importlib.import_module("release-macos")
TAG = "v2.8.0"
SHA = "a"*40
TARGET = Path(__file__).resolve().parents[1] / "target"


class MacReleaseTests(unittest.TestCase):
    def setUp(self):
        self.dir = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.key = self.dir / "test.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", self.key], check=True)
        self.key.chmod(0o600)
        self.public = pub.manifest.public_key(self.key.read_bytes())
        self.enterContext(patch.dict(os.environ, DECK_UPDATE_PUBLIC_KEY=self.public,
                                     DECK_RELEASE_SIGNING_KEY_FILE=str(self.key)))
        self.enterContext(patch.object(pub, "trusted_key", return_value=self.public))
        self.enterContext(patch.object(pub, "tag_commit", return_value=SHA))
        self.enterContext(patch.object(mac, "prerequisites"))
        self.verify = self.enterContext(patch.object(mac, "verify"))
        self.enterContext(patch.object(mac, "package_version", return_value=TAG[1:]))
        self.release = dict(tag_name=TAG, id=7, draft=False, prerelease=False, immutable=False, assets=[])
        self.uploads = []
        self.git_status = ""
        self.head = SHA
        self.git_fetches = []
        self.builds = 0
        self.info = {}
        self.remote = self.dir / "remote"
        self.remote.mkdir()
        self.add_target(pub.LINUX)
        self.enterContext(patch.object(pub, "run", side_effect=self.fake_command))
        self.enterContext(patch.object(pub, "api", side_effect=lambda *args: self.release.copy()))
        self.enterContext(patch.object(pub, "download", side_effect=self.fake_download))
        self.enterContext(patch.object(mac, "BINARY", self.dir / "deck"))
        self.enterContext(patch.object(mac, "RECOVERY", self.dir))

    def add_target(self, target):
        name, _, _ = pub.names(TAG, target)
        (self.remote/name).write_bytes(target.encode())
        self.info[target] = dict(version=TAG[1:], git_sha=SHA, target=target, build_id=str(uuid.uuid4()))
        info = self.dir / "build.json"
        info.write_text(json.dumps(self.info[target]))
        with patch.dict(os.environ, DECK_RELEASE_SIGNING_KEY=self.key.read_text()):
            pub.manifest.package(TAG, SHA, info, self.remote, target)
        pub.manifest.checksums(TAG, self.remote, self.info)
        self.refresh()

    def refresh(self):
        ids = {a["name"]: a["id"] for a in self.release["assets"]}
        self.release["assets"] = [dict(name=p.name, id=ids.get(p.name, max(ids.values(), default=0)+i+1),
                                       size=p.stat().st_size)
                                  for i,p in enumerate(sorted(self.remote.iterdir()))]

    def fake_download(self, asset, dest):
        dest.write_bytes((self.remote/asset["name"]).read_bytes())

    def fake_command(self, *args, **kwargs):
        if args[0] == "git":
            if args[1] == "fetch":
                self.git_fetches.append(args)
            return {"status":self.git_status, "rev-parse":self.head}.get(args[1], "")
        if args[:2] == ("cargo", "build"):
            self.build_target = kwargs["env"].get("CARGO_TARGET_DIR")
            self.builds += 1
            mac.BINARY.write_bytes(pub.DARWIN.encode())
            self.info[pub.DARWIN] = dict(version=TAG[1:], git_sha=SHA, target=pub.DARWIN, build_id=str(uuid.uuid4()))
        elif args[-1] == "build-info":
            return json.dumps(self.info[Path(args[0]).read_text()])
        elif args[:3] == ("gh", "release", "upload"):
            path = Path(args[4])
            self.uploads.append(path.name)
            if len(self.uploads) == getattr(self, "fail_at", None):
                raise ValueError("upload interrupted")
            self.assertEqual("--clobber" in args, path.name == "checksums.txt")
            (self.remote/path.name).write_bytes(path.read_bytes())
            self.refresh()
            if len(self.uploads) == getattr(self, "conflict_at", None):
                (self.remote / "checksums.txt").write_bytes(b"concurrent change")
        elif args[0] == "codesign":
            self.assertEqual(args[1:3], ("--verify", "--strict"))
            if getattr(self, "invalid_code", False):
                raise subprocess.CalledProcessError(1, args)
        else:
            self.fail(args)
        return ""

    def test_default_dry_run_and_publish_then_idempotent(self):
        mac.main([])
        self.assertEqual(self.uploads, [])
        mac.main(["--tag", TAG, "--publish"])
        binary, metadata, sig = pub.names(TAG, pub.DARWIN)
        self.assertEqual(self.uploads, [binary, sig, "checksums.txt", metadata])
        mac.main(["--publish"])
        self.assertEqual(self.builds, 2)
        self.assertEqual(len(self.uploads), 4)
        self.assertEqual(len(list(self.remote.iterdir())), 7)
        self.info[pub.DARWIN]["git_sha"] = "b"*40
        with self.assertRaises(ValueError):
            mac.main(["--publish"])

    def test_release_build_overrides_inherited_target(self):
        with patch.dict(os.environ, CARGO_TARGET_DIR=str(self.dir / "other")):
            mac.main(["--dry-run"])
        self.assertEqual(self.build_target, str(TARGET))

    def test_verify_only(self):
        mac.main(["--verify-only"])
        self.verify.assert_called_once()
        self.assertEqual((self.uploads, self.builds), ([], 0))

    def test_codesign_failure_blocks_signing_and_publication(self):
        self.invalid_code = True
        with patch.object(pub.manifest, "package") as sign, self.assertRaises(subprocess.CalledProcessError):
            mac.main(["--publish"])
        sign.assert_not_called()
        self.assertFalse(self.uploads)

    def test_checkout_key_and_release_preconditions(self):
        with patch.object(self, "head", "b"*40), self.assertRaisesRegex(ValueError, f"{SHA}.*{'b'*40}"):
            mac.main(["--publish"])
        self.assertTrue(self.git_fetches)
        self.assertIn(f"+refs/tags/{TAG}:refs/remotes/origin/deck-release-tags/{TAG}", self.git_fetches[-1])
        self.assertNotIn(f"refs/tags/{TAG}:refs/tags/{TAG}", self.git_fetches[-1])
        with patch.object(self, "git_status", "?? file"), self.assertRaises(ValueError):
            mac.main(["--publish"])
        for field, bad in (("immutable", True), ("draft", True), ("prerelease", True), ("assets", [])):
            with patch.dict(self.release, {field:bad}), self.assertRaises(ValueError):
                mac.main(["--publish"])
        with patch.object(pub.manifest, "public_key", return_value="0"*64), self.assertRaises(ValueError):
            mac.main(["--publish"])
        self.key.chmod(0o644)
        with self.assertRaises(ValueError):
            mac.main(["--publish"])
        self.assertEqual((self.uploads, self.builds), ([], 0))

    def test_tampered_linux_and_concurrent_change(self):
        path = self.remote/"checksums.txt"
        original = path.read_bytes()
        path.write_bytes(b"0"*64 + original[64:])
        with self.assertRaises(ValueError):
            mac.main(["--publish"])
        path.write_bytes(original)
        self.verify.side_effect = lambda: path.write_bytes(b"1"*64 + original[64:])
        with self.assertRaises(ValueError):
            mac.main(["--publish"])
        self.assertFalse(self.uploads)

    def test_interrupted_upload_stops_and_keeps_original(self):
        original = (self.remote/"checksums.txt").read_bytes()
        for self.fail_at in range(1,5):
            self.uploads.clear()
            for name in pub.names(TAG, pub.DARWIN):
                (self.remote/name).unlink(missing_ok=True)
            (self.remote/"checksums.txt").write_bytes(original)
            self.refresh()
            with self.assertRaisesRegex(ValueError, "checksums"):
                mac.main(["--publish"])
            self.assertEqual(len(self.uploads), self.fail_at)
            self.assertFalse((self.remote/pub.names(TAG,pub.DARWIN)[1]).exists())
            self.assertTrue(any(p.read_bytes()==original for p in self.dir.glob("*/checksums.txt")
                                if p.parent != self.remote))

    def test_concurrent_checksum_change_before_clobber(self):
        self.conflict_at = 2
        with self.assertRaisesRegex(ValueError, "checksums"):
            mac.main(["--publish"])
        self.assertEqual(len(self.uploads), 2)
        self.assertEqual((self.remote / "checksums.txt").read_bytes(), b"concurrent change")

    def test_post_upload_verification_detects_tampering(self):
        self.conflict_at = 4
        with self.assertRaisesRegex(ValueError, "Original checksums"):
            mac.main(["--publish"])
        self.assertEqual(len(self.uploads), 4)

    def test_linux_guard_validates_existing_release_with_mac(self):
        self.add_target(pub.DARWIN)
        with patch.object(pub, "api", return_value=[[self.release]]):
            pub.publish_linux(TAG,SHA,False)
            self.info[pub.LINUX]["git_sha"] = "b"*40
            with self.assertRaises(ValueError):
                pub.publish_linux(TAG,SHA,False)
            self.release["assets"] = []
            with self.assertRaises(ValueError):
                pub.publish_linux(TAG,SHA,False)
        self.assertFalse(self.uploads)

    def test_identity_changes_prevent_first_upload(self):
        for field in ("release", "checksums"):
            def change_id():
                obj = self.release if field == "release" else pub.assets_for(self.release, TAG)["checksums.txt"]
                obj["id"] += 1
            self.verify.side_effect = change_id
            with self.assertRaisesRegex(ValueError, "changed"):
                mac.main(["--publish"])
            self.assertFalse(self.uploads)

    def test_untrusted_signature_or_partial_mac_blocks_publication(self):
        sig = self.remote/pub.names(TAG,pub.LINUX)[2]
        original = sig.read_bytes()
        sig.write_bytes(bytes(64))
        with self.assertRaises(subprocess.CalledProcessError):
            mac.main(["--publish"])
        sig.write_bytes(original)
        (self.remote/pub.names(TAG, pub.DARWIN)[0]).write_bytes(b"partial")
        self.refresh()
        with self.assertRaisesRegex(ValueError, "Partial"):
            mac.main(["--publish"])
        self.assertEqual((self.uploads, self.builds), ([], 0))

    def test_explicit_key_overrides_environment(self):
        with patch.dict(os.environ, DECK_RELEASE_SIGNING_KEY_FILE="/nonexistent"):
            mac.main(["--key", str(self.key), "--dry-run"])
        self.assertEqual((self.uploads, self.builds), ([], 1))


class LocalVerificationTests(unittest.TestCase):
    def test_old_python_exits_before_importing_tomllib(self):
        with patch.object(sys, "version_info", (3, 10)), patch.dict(sys.modules, tomllib=None):
            with self.assertRaisesRegex(SystemExit, r"Python 3\.11"):
                runpy.run_path(mac.__file__)

    def test_reviewed_key_must_match_environment(self):
        with patch.dict(os.environ):
            os.environ.pop("DECK_UPDATE_PUBLIC_KEY", None)
            key = pub.trusted_key()
            os.environ["DECK_UPDATE_PUBLIC_KEY"] = key.upper()
            self.assertEqual(pub.trusted_key(), key)
            os.environ["DECK_UPDATE_PUBLIC_KEY"] = "0"*64
            with self.assertRaises(ValueError):
                pub.trusted_key()

    @patch.dict(os.environ, CARGO_TARGET_DIR="/other/target", PYTHONDONTWRITEBYTECODE="0")
    def test_native_commands_use_private_short_tmp_and_offline_updater(self):
        commands = []
        def record(*args, env):
            tmp = Path(env["TMPDIR"])
            self.assertEqual(tmp.stat().st_mode & 0o777, 0o700)
            self.assertEqual(tmp.resolve(), tmp)
            self.assertEqual(env["DECK_UPDATE_DISABLED"], "1")
            if args[0] == "cargo":
                self.assertEqual(env.get("CARGO_TARGET_DIR"), str(TARGET))
            if args[0] == sys.executable:
                self.assertEqual(env.get("PYTHONDONTWRITEBYTECODE"), "1")
            commands.append(args)

        directory = tempfile.TemporaryDirectory
        with patch.object(pub, "run", side_effect=record), \
                patch.object(mac.tempfile, "TemporaryDirectory", side_effect=lambda **kw: directory()):
            mac.verify()
        self.assertIn(("cargo", "test", "--locked", "-p", "deck2"), commands)
        self.assertIn(("bun", "run", "build"), commands)
        self.assertIn(("node", "scripts/dictation-browser.cjs", "target/debug/deck"), commands)
        self.assertFalse(any("xcode-select" in cmd for cmd in commands))
