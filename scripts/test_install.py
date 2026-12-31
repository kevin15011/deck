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
OPT_OUT_PAYLOAD = b"""#!/bin/bash
if [[ $1 == managed-protocol ]]; then echo deck-managed-v2; exit; fi
[[ $1 == install-verified && $2 == --no-autostart ]] || exit 91
echo invoked > "$HOME/registration"
mv -f -- "$0" "$HOME/.local/bin/deck"
"""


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
        self.install("Linux", "x86_64", "linux-x64", "sha256sum",
                     "--no-autostart", payload=OPT_OUT_PAYLOAD)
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

    def mac(self, *args, checks=None, pages=(), python=True, digest=None, payload=b"mac"):
        import json
        self.mock("sha256sum", f"""exec "{sys.executable}" -c 'import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest(), " -")'""")
        if python and not (self.tools / "python3").exists():
            (self.tools / "python3").symlink_to(sys.executable)
        self.mock("curl", r'''url="${!#}"
echo "$url" >> "$HOME/log"
while [[ "$1" != --output ]]; do shift; done
case "$url" in
    */latest) echo "${url%latest}tag/v2.12.0" ;;
    */v2.12.0/checksums.txt|*/v2.7.3/checksums.txt) printf '%s' "$ROWS" > "$2" ;;
    */v2.10.0/checksums.txt) echo "$HASH  deck_v2.10.0_darwin-arm64" > "$2" ;;
    https://api.github.com/*per_page=100*page=*)
        page="$HOME/${url##*=}"
        [[ -f "$page" ]] || exit 22
        printf '%s' "$(< "$page")" > "$2" ;;
    */deck_*_darwin-arm64) printf '%s' "$MOCK_PAYLOAD" > "$2" ;;
    *) exit 22 ;;
esac''')
        for number, page in enumerate(pages, 1):
            (self.root / str(number)).write_text(page if isinstance(page, str) else json.dumps(page))
        (self.root / "log").write_text("")
        return subprocess.run(["/bin/bash", INSTALLER.resolve(), *args], cwd=self.root, capture_output=True, text=True,
            env=dict(HOME=str(self.root), PATH=str(self.tools), MOCK_OS="Darwin",
                     MOCK_ARCH="arm64", MOCK_PAYLOAD=payload.decode(),
                      HASH=digest or hashlib.sha256(payload).hexdigest(),
                     ROWS=checks if checks is not None else "a"*64+"  deck_v2.12.0_linux-x64"))

    @staticmethod
    def release(tag, **flags):
        names = [f"deck_{tag}_darwin-arm64", "checksums.txt",
                 "deck-update-aarch64-apple-darwin.json", "deck-update-aarch64-apple-darwin.json.sig"]
        return dict(dict(tag_name=tag, draft=False, prerelease=False,
                         assets=[dict(name=n) for n in names]), **flags)

    def test_highest_complete_mac_across_pages(self):
        result = self.mac(pages=[[self.release("v2.9.0")]*100,
            [self.release("v2.10.0"), self.release("v2.11.0", draft=True),
             self.release("v2.13.0", prerelease=True), self.release("v2.014.0"),
             self.release("v2.15.0", assets=[])]])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.destination.read_bytes(), b"mac")
        self.assertIn("/v2.10.0/deck_v2.10.0_darwin-arm64", (self.root/"log").read_text())

    def test_mac_discovery_preserves_opt_out(self):
        result = self.mac("--no-autostart", pages=[[self.release("v2.10.0")]], payload=OPT_OUT_PAYLOAD)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.root / "registration").exists())
        self.assertEqual(self.destination.read_bytes(), OPT_OUT_PAYLOAD)

    def test_mac_discovery_ignores_working_directory_modules(self):
        (self.root / "json.py").write_text('open("imported", "w").close()\n')
        result = self.mac(pages=[[self.release("v2.10.0")]])
        self.assertFalse((self.root / "imported").exists())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.destination.read_bytes(), b"mac")

    def test_mac_python_stub_reports_install_or_pin(self):
        self.mock("python3", "exit 1")
        result = self.mac(pages=[[self.release("v2.10.0")]])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Python 3", result.stderr)
        self.assertIn("--version", result.stderr)
        self.assertNotIn("api.github", (self.root / "log").read_text())

    def test_mac_latest_needs_no_python(self):
        result = self.mac(checks=hashlib.sha256(b"mac").hexdigest()+"  deck_v2.12.0_darwin-arm64", python=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("api.github", (self.root/"log").read_text())

    def test_absent_mac_pin_and_python_diagnostic(self):
        for args in [(TAG,), ("--version", TAG), ()]:
            result = self.mac(*args, checks="a"*64+f"  deck_{TAG if args else 'v2.12.0'}_linux-x64", python=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("darwin-arm64" if args else "Python 3", result.stderr)
            self.assertNotIn("api.github", (self.root/"log").read_text())

    def test_mac_failures_preserve_install(self):
        row = "a"*64+"  deck_v2.12.0_linux-x64\n"
        for checks in ("", row*2, row+"bad", row.replace("linux", "unknown")):
            self.assertNotEqual(self.mac(checks=checks).returncode, 0)
            self.assertNotIn("api.github", (self.root/"log").read_text())
        # curl --fail returns 22 for rate limits. Never retry or use a partial listing.
        full = [self.release("v2.10.0")] * 100
        for pages, diagnostic in (([full], "lookup failed"), (["{"], "Invalid GitHub"),
                                  ([{}], "Invalid GitHub"), ([[]], "No complete"),
                                  ([[self.release("v2.10.0")]], "checksum mismatch"),
                                  ([[self.release("v2.0.0", draft=True)]*100]*3, "No complete")):
            result = self.mac(pages=pages, digest="0"*64)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(diagnostic, result.stderr)
            self.assertEqual((self.root/"log").read_text().count("api.github"),
                             2 if pages == [full] else len(pages))
            self.assertEqual(self.destination.read_bytes(), b"old Deck binary")
        self.destination.unlink()
        self.destination.mkdir()
        self.assertNotEqual(self.mac().returncode, 0)
