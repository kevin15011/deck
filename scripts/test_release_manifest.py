import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import uuid


SCRIPT = Path(__file__).with_name("release-manifest.py")
TAG = "v2.7.3"
COMMIT = "a" * 40
TARGETS = {
    "x86_64-unknown-linux-gnu": "linux-x64",
    "aarch64-apple-darwin": "darwin-arm64",
}


class ReleaseManifestTests(unittest.TestCase):
    def setUp(self):
        self.assets = Path(self.enterContext(tempfile.TemporaryDirectory()))
        key = self.assets / "test-key.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", key], check=True)
        self.public_pem = self.assets / "test-public.pem"
        subprocess.run(
            ["openssl", "pkey", "-in", key, "-pubout", "-out", self.public_pem],
            check=True,
        )
        self.env = {
            **os.environ,
            "DECK_RELEASE_SIGNING_KEY": key.read_text(),
            "DECK_UPDATE_PUBLIC_KEY": subprocess.check_output(
                [sys.executable, SCRIPT, "public-key", key], text=True
            ).strip(),
        }
        self.build_info = self.assets / "build-info.json"
        self.build_id = str(uuid.uuid4())

    def package(self, target, build_target):
        self.build_info.write_text(json.dumps({
            "version": TAG[1:], "target": build_target, "git_sha": COMMIT,
            "build_id": self.build_id,
        }))
        return subprocess.run(
            [sys.executable, SCRIPT, "package", "--target", target, TAG,
             COMMIT, self.build_info, self.assets],
            env=self.env, capture_output=True, text=True,
        )

    def test_signed_manifests_and_combined_checksums(self):
        checksums = []
        for target, catalog_key in TARGETS.items():
            with self.subTest(target=target):
                name = f"deck_{TAG}_{catalog_key}"
                binary = catalog_key.encode()
                sha256 = hashlib.sha256(binary).hexdigest()
                (self.assets / name).write_bytes(binary)
                result = self.package(target, target)
                self.assertEqual(result.returncode, 0, result.stderr)
                path = self.assets / f"deck-update-{target}.json"
                manifest = json.loads(path.read_text())
                self.assertEqual(manifest["target"], target)
                self.assertEqual(manifest["build_id"], self.build_id)
                self.assertEqual(manifest["sha256"], sha256)
                self.assertEqual(
                    manifest["url"],
                    f"https://github.com/kevin15011/deck/releases/download/{TAG}/{name}",
                )
                signature = subprocess.run(
                    ["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                     "-inkey", self.public_pem, "-in", path,
                     "-sigfile", path.with_suffix(".json.sig")],
                    capture_output=True, text=True,
                )
                self.assertEqual(signature.returncode, 0, signature.stderr)
                checksums.append(f"{sha256}  {name}")
        result = subprocess.run(
            [sys.executable, SCRIPT, "checksums", TAG, self.assets],
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertCountEqual((self.assets / "checksums.txt").read_text().splitlines(), checksums)

    def test_rejects_mismatched_build_target(self):
        target = "aarch64-apple-darwin"
        (self.assets / f"deck_{TAG}_darwin-arm64").write_bytes(b"binary")
        result = self.package(target, "x86_64-unknown-linux-gnu")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match this release", result.stderr)
        self.assertFalse((self.assets / f"deck-update-{target}.json").exists())

    def test_rejects_unsupported_target(self):
        result = self.package("x86_64-apple-darwin", "x86_64-apple-darwin")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(list(self.assets.glob("deck-update-*.json*")))

    def test_merge_replaces_only_requested_digest_in_catalog_order(self):
        path = self.assets / "checksums.txt"
        linux = f"{'a'*64}  deck_{TAG}_linux-x64\n"
        mac = f"  deck_{TAG}_darwin-arm64\n"
        (self.assets / f"deck_{TAG}_darwin-arm64").write_bytes(b"mac")
        cmd = [sys.executable, SCRIPT, "merge-checksums", "--target",
               "aarch64-apple-darwin", TAG, self.assets]
        for original in (linux, "b"*64 + mac + linux):
            path.write_text(original)
            subprocess.run(cmd, check=True)
            self.assertEqual(path.read_text(), linux + hashlib.sha256(b"mac").hexdigest() + mac)
        for bad in ("", linux*2, linux[1:], linux.replace(TAG, "v2.0.0"),
                    linux.replace("linux", "other"), linux.replace("  ", " "), linux+"\n"):
            path.write_text(bad)
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
            self.assertEqual(path.read_text(), bad)
