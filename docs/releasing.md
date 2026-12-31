# Releasing Deck 2

Deck 2 releases are published to `kevin15011/deck` from stable `v2.*` tags on `main`. Releases target both GNU/Linux x86-64 (`x86_64-unknown-linux-gnu` on Ubuntu 22.04) and macOS Apple Silicon (`aarch64-apple-darwin` on `macos-15`).

## Configure the signing key once

From the repository root, run this with OpenSSL 3, Python 3.11 or newer, and a GitHub CLI account that can manage Actions settings in `kevin15011/deck`.

```bash
bash -ec 'umask 077; set -C; key="$HOME/.config/deck-release/ed25519.pem"; mkdir -p "${key%/*}"; openssl genpkey -algorithm ED25519 > "$key"; publisher=$(python3 scripts/release-manifest.py public-key "$key"); gh secret set DECK_RELEASE_SIGNING_KEY --repo kevin15011/deck < "$key"; gh variable set DECK_UPDATE_PUBLIC_KEY --repo kevin15011/deck --body "$publisher"'
```

Keep a secure backup of the private PEM. If a GitHub settings command fails, retry the following commands with that PEM.

```bash
key="$HOME/.config/deck-release/ed25519.pem"
gh secret set DECK_RELEASE_SIGNING_KEY --repo kevin15011/deck < "$key"
gh variable set DECK_UPDATE_PUBLIC_KEY --repo kevin15011/deck \
  --body "$(python3 scripts/release-manifest.py public-key "$key")"
```

The release build embeds the 64-character hexadecimal public key from the Actions variable. The signer verifies that the private key matches the public key used for compilation.

## Update discovery

A standalone source build with no settings uses the reviewed Ed25519 public key in `crates/host/src/updater/service.rs` and the official GitHub release assets `deck-update-<target>.json` and `.json.sig`. The host checks at startup and every six hours without opening Settings. Embedded hosts using `Update::open` need an explicit key.

- Set `DECK_UPDATE_DISABLED=1` in the host process to prevent background and manual updater requests, even with explicit settings. This leaves saved update state intact. Unset it or set it to `0` to allow checks on the next start.
- Runtime values override build values independently for `DECK_UPDATE_PUBLIC_KEY` and `DECK_UPDATE_FEED_URL`. A key alone selects the official feed. Any explicit URL requires an explicit key. Empty or malformed settings never select fallback trust.
- In **Settings → Application**, download and activate a newer verified release explicitly. Activation can replace a locally modified executable with the official binary. Keep a separate copy of any development build you need.

For key rotation, coordinate the source pin, Actions public variable and private signer. Distribute the new public key through a trusted build or administrator override before switching signers. Older installations that cannot verify the new signature need a trusted manual upgrade. Never provision trust from release metadata or commit the private key.

## Publish v2.0.0

After the release changes land on `main` and CI passes, tag the verified commit. The tag version must match `crates/host/Cargo.toml`.

```bash
git fetch origin main
git tag -a v2.0.0 origin/main -m "Deck 2.0.0"
git push origin v2.0.0
```

The tag workflow runs CI on Linux and macOS Apple Silicon, builds and probes both native binaries, signs both manifests, and uploads seven assets before publishing the release.

| Asset | Contents |
| --- | --- |
| `deck_v2.2.0_linux-x64` | Raw `deck` executable for Linux x86-64 |
| `deck_v2.2.0_darwin-arm64` | Raw `deck` executable for macOS Apple Silicon |
| `checksums.txt` | Combined SHA-256 checksums for all release binaries |
| `deck-update-x86_64-unknown-linux-gnu.json` | Signed update metadata for Linux x86-64 |
| `deck-update-x86_64-unknown-linux-gnu.json.sig` | Raw 64-byte Ed25519 signature over the Linux JSON bytes |
| `deck-update-aarch64-apple-darwin.json` | Signed update metadata for macOS Apple Silicon |
| `deck-update-aarch64-apple-darwin.json.sig` | Raw 64-byte Ed25519 signature over the macOS JSON bytes |

The updater resolves the manifest from GitHub’s latest release. The manifest declares the earliest compatible state schema. Review that floor in `scripts/release-manifest.py` when releasing a breaking state migration.

## Install

Run from a checkout or download `scripts/install.sh` from the tagged source. A version argument pins the download. The default is the latest stable Deck 2 release.

```bash
bash scripts/install.sh
DECK_INSTALL_DIR="$HOME/bin" bash scripts/install.sh v2.0.0
```

The installer obtains the binary and its checksum from the same release over HTTPS, then atomically replaces the executable in `DECK_INSTALL_DIR` or `~/.local/bin`.

### Login registration release gate

Before publishing a release that enables login startup, validate the verified installer in isolated Apple Silicon macOS GUI and GNU/Linux x86-64 systemd user sessions. Fixture tests cover file generation and lifecycle behavior. They cannot establish how the operating system tracks the service during logout or handoff.

1. Install under a path with spaces. Check `deck autostart status`. On macOS inspect `~/Library/LaunchAgents/com.kevin15011.deck.plist`. On Linux inspect `deck.service` and its `default.target.wants` link under the user's systemd configuration.
2. Log out and back in. Confirm one foreground parent, one host and no browser launch. Repeat with a competing manual launch. Exercise an ordinary restart and two distinct signed releases. Confirm the parent survives, each host has a fresh boot ID and deferred updates remain staged.
3. Exercise failed activation, recovery, graceful stop during handoff and intentional `deck stop`. Verify one queued message runs exactly once after an interrupted attempt settles. Confirm no automatic relaunch before the next login.
4. Check installation with `--no-autostart`, explicit migration, unavailable manager, repair and reinstall. Disable while work is active and confirm the current host stays up. Stop it before uninstalling. Check that foreign service files and user data survive.

For rollback, disable future starts, settle work and resolve pending activation before replacing a lifecycle-aware build. The legacy installer fallback refuses to overwrite a directory with Deck's update lock file.
