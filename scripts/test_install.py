import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


INSTALLER = Path(__file__).with_name("install.sh")
TAG = "v2.7.3"
PAYLOAD = b"new Deck binary"


class InstallerTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.install_dir = self.root / ".local/bin"
        self.install_dir.mkdir(parents=True)
        self.destination = self.install_dir / "deck"
        self.destination.write_bytes(b"old Deck binary")
        for command in ("awk", "chmod", "mkdir", "mktemp", "mv", "rm"):
            (self.tools / command).symlink_to(shutil.which(command))
        self.mock("uname", """case "$1" in
    -s) printf '%s\n' "$MOCK_OS" ;;
    -m) printf '%s\n' "$MOCK_ARCH" ;;
    *) exit 1 ;;
esac""")
        self.mock("curl", """while [[ "$1" != --output ]]; do shift; done
printf '%s\n' "$3" >> "$MOCK_DOWNLOADS"
case "$3" in
    */checksums.txt) printf '%s  %s\n' "$MOCK_DIGEST" "$MOCK_ASSET" > "$2" ;;
    */"$MOCK_ASSET") printf '%s' "$MOCK_PAYLOAD" > "$2" ;;
    *) exit 1 ;;
esac""")

    def mock(self, name, script):
        path = self.tools / name
        path.write_text(f"#!/bin/bash\n{script}\n")
        path.chmod(0o755)

    def install(self, os_name, arch, catalog_key, hash_tool, *options, payload=PAYLOAD, failure=None, digest=None):
        if hash_tool == "shasum":
            self.mock(hash_tool, f"""[[ $# == 2 && "$1" == -a && "$2" == 256 ]] || exit 1
exec "{sys.executable}" -c 'import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest(), " -")'""")
        else:
            self.mock(hash_tool, f"""[[ $# == 0 ]] || exit 1
exec "{sys.executable}" -c 'import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest(), " -")'""")
        downloads = self.root / "downloads"
        asset = f"deck_{TAG}_{catalog_key}"
        with self.destination.open("rb") as old:
            result = subprocess.run(
                ["/bin/bash", INSTALLER, TAG, *options],
                env={
                    "HOME": str(self.root), "PATH": str(self.tools), "MOCK_OS": os_name,
                    "MOCK_ARCH": arch, "MOCK_ASSET": asset, "MOCK_DOWNLOADS": str(downloads),
                    "MOCK_DIGEST": digest or hashlib.sha256(payload).hexdigest(),
                    "MOCK_PAYLOAD": payload.decode(),
                },
                capture_output=True, text=True,
            )
            self.assertEqual(old.read(), b"old Deck binary")
            if failure:
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(failure, result.stderr)
                self.assertEqual(self.destination.read_bytes(), b"old Deck binary")
            elif catalog_key:
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.destination.read_bytes(), payload)
                self.assertNotEqual(os.fstat(old.fileno()).st_ino, self.destination.stat().st_ino)
                self.assertTrue(os.access(self.destination, os.X_OK))
                self.assertEqual(downloads.read_text().splitlines()[-1].split("/")[-1], asset)
            else:
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(f"{os_name}/{arch}", result.stderr)
                self.assertFalse(downloads.exists())
                self.assertEqual(self.destination.read_bytes(), b"old Deck binary")

    def test_linux_x64(self):
        self.install("Linux", "x86_64", "linux-x64", "sha256sum")

    def test_darwin_arm64_and_shasum_fallback(self):
        (self.tools / "chmod").unlink()
        self.mock("chmod", f'''[[ $# == 3 && "$1" == -- && "$2" == 0755 ]] || {{
    printf '%s\\n' 'Expected chmod -- 0755 <file>' >&2
    exit 1
}}
exec "{shutil.which('chmod')}" "$@"''')
        self.install("Darwin", "arm64", "darwin-arm64", "shasum")

    def test_intel_macos_is_rejected(self):
        self.install("Darwin", "x86_64", None, "shasum")

    def test_verified_installer_delegates_atomic_replacement_and_opt_out(self):
        payload = b"""#!/bin/bash
if [[ $1 == managed-protocol ]]; then echo deck-managed-v2; exit; fi
[[ $1 == install-verified && $2 == --no-autostart ]] || exit 91
echo invoked > "$HOME/registration"
mv -f -- "$0" "$HOME/.local/bin/deck"
"""
        self.install("Linux", "x86_64", "linux-x64", "sha256sum",
                     "--no-autostart", payload=payload)
        self.assertTrue((self.root / "registration").exists())

    def test_verified_install_defaults_to_reconciliation(self):
        payload = b"""#!/bin/bash
if [[ $1 == managed-protocol ]]; then echo deck-managed-v2; exit; fi
[[ $1 == install-verified && $# == 1 ]] || exit 92
echo invoked > "$HOME/registration"
mv -f -- "$0" "$HOME/.local/bin/deck"
"""
        self.install("Darwin", "arm64", "darwin-arm64", "shasum", payload=payload)
        self.assertTrue((self.root / "registration").exists())

    def test_bad_checksum_never_executes_registration(self):
        payload = b'#!/bin/bash\necho attempted > "$HOME/attempted"\n'
        self.install("Linux", "x86_64", "linux-x64", "sha256sum",
                     payload=payload, digest="0" * 64, failure="checksum mismatch")
        self.assertFalse((self.root / "attempted").exists())

    def test_legacy_payload_cannot_bypass_update_lock(self):
        (self.install_dir / ".deck-update.lock").touch()
        self.install("Linux", "x86_64", "linux-x64", "sha256sum",
                     failure="legacy build")

    def test_legacy_payload_refuses_interrupted_activation_without_lock(self):
        (self.install_dir / ".deck-activation.json").touch()
        self.install("Linux", "x86_64", "linux-x64", "sha256sum",
                     failure="legacy build")

    def test_compatible_installer_failure_does_not_fall_back_to_mv(self):
        payload = b"""#!/bin/bash
if [[ $1 == managed-protocol ]]; then echo deck-managed-v2; exit; fi
echo "update in progress" >&2
exit 1
"""
        self.install("Linux", "x86_64", "linux-x64", "sha256sum",
                     payload=payload, failure="update in progress")
