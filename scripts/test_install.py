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

    def install(self, os_name, arch, catalog_key, hash_tool):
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
                ["/bin/bash", INSTALLER, TAG],
                env={
                    "HOME": str(self.root), "PATH": str(self.tools), "MOCK_OS": os_name,
                    "MOCK_ARCH": arch, "MOCK_ASSET": asset, "MOCK_DOWNLOADS": str(downloads),
                    "MOCK_DIGEST": hashlib.sha256(PAYLOAD).hexdigest(),
                    "MOCK_PAYLOAD": PAYLOAD.decode(),
                },
                capture_output=True, text=True,
            )
            self.assertEqual(old.read(), b"old Deck binary")
            if catalog_key:
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.destination.read_bytes(), PAYLOAD)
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
