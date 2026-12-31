# Releasing Deck 2

GitHub Actions runs CI on Linux and publishes GNU/Linux x86-64 independently. A maintainer can attach Apple Silicon assets later, skipping any number of intermediate tags. If branch protection is enabled on `main`, remove `verify-macos` from the required checks and require the Linux `verify` check. Keep releases mutable so assets can be attached.

## Linux publication

Increase the stable 2.x.y package version in `crates/host/Cargo.toml` on `main`. Alternatively, push a matching `v2.x.y` tag for a commit on `main`. The workflow runs Linux CI, builds and probes on Ubuntu 22.04, then signs and publishes the Linux binary, manifest, detached signature and Linux-only `checksums.txt`. Review the schema floor in `scripts/release-manifest.py` before breaking state compatibility.

Publication is serialized. An older delayed run leaves a higher stable release marked latest. A rerun authenticates the existing release and checks the native binary's commit before skipping it. If the tag, release or assets conflict, inspect them and the original workflow run before retrying. Never delete a release or overwrite Linux assets to force a rerun. Use a fresh version for a corrected binary.

When releases queue in quick succession, GitHub Actions can cancel an intermediate pending job in the publication concurrency group. If you need that release, manually rerun the Release workflow for that tag after the queue clears.

## Configure the signing key once

For a new trust root only, coordinate the reviewed source pin first. For the existing publisher, restore the original key from secure backup. Key generation requires OpenSSL 3, Python 3.11 or newer, and a GitHub CLI account that can manage Actions settings in `kevin15011/deck`.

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

Linux and macOS first check the signed metadata on GitHub’s latest release. Only the implicit standalone Apple Silicon feed can search older releases, and only when both files return 404. It examines up to three pages of 100 releases and chooses the highest numeric stable v2 tag with all four required Mac assets. Partial metadata, invalid signatures, rate limits and incomplete searches without a proven update leave saved candidates intact. Retry later. Older Mac clients show a metadata error until the latest tag gains Mac assets or the user manually installs a build with this discovery support.

## Attach an Apple Silicon build

Choose a tag that includes `scripts/release-macos.py`. Older tags such as `v2.6.0` predate the script and cannot use this workflow.

Use a clean checkout on a native Apple Silicon Mac with Apple Command Line Tools, the pinned Rust toolchain, Python 3.11+, OpenSSL 3 on PATH, Bun 1.4.0, Node, and GitHub CLI authenticated for release writes to `kevin15011/deck`. Use a graphical session for the browser checks. The script runs the Python tests, frozen frontend install, type checks, Chromium installation, frontend tests and build, macOS smoke tests, Rust suite and dictation checks. It leaves the global Xcode selection alone.

Store the existing private PEM outside the checkout with mode 0600. The script prefers `--key PATH`, then `DECK_RELEASE_SIGNING_KEY_FILE`, then `~/.config/deck-release/ed25519.pem`. Never paste PEM contents into commands, logs or the repository. The derived public key must match the reviewed pin and any configured `DECK_UPDATE_PUBLIC_KEY`.

```bash
python3 scripts/release-macos.py --verify-only
git fetch origin main --tags
tag=$(gh release view --repo kevin15011/deck --json tagName --jq .tagName)
git switch --detach "$tag"
python3 scripts/release-macos.py --dry-run --tag "$tag"
python3 scripts/release-macos.py --publish --tag "$tag"
```

Preserve local edits in a separate worktree before switching commits. Verification alone requires neither signing credentials nor a release. Omit the tag to target the latest stable release, or choose an existing stable tag on `origin/main`. HEAD must match the peeled tag and package version. A complete verified Mac publication exits before rebuilding. Dry-run is the default and signs in temporary storage. Only `--publish` uploads. A Linux run cannot establish native macOS verification.

### Recovery

Run one publisher per tag. The script checks the release and checksum identity again before the first upload. It saves the original checksum bytes under `~/.config/deck-release/recovery/` and prints the exact path. It uploads the Mac binary, detached signature, merged checksums and finally the JSON completion marker. It checks for concurrent changes again before replacing checksums and before publishing the JSON. These checks cannot lock GitHub against another writer. It then downloads and verifies all seven assets. It never changes latest.

After an interruption, stop other writers and inspect the release ID, tag commit, asset list and saved checksum file. If all assets are present, rerun dry-run to verify. If the publication is partial, first confirm the Linux row against the signed Linux manifest and binary. With release-owner approval, remove only the incomplete Mac assets (JSON first if present) and restore the saved original checksums if missing or changed by that attempt. Preserve any concurrent publication and investigate unexpected changes before proceeding. Rerun dry-run and publish from the same tag. Never replace Linux binaries or signed metadata.

## Install

Run from a checkout or download `scripts/install.sh` from the tagged source. A positional version or `--version` pins that exact tag and fails if the platform is missing. Linux installs from latest. On Apple Silicon, a valid latest checksum file without a Mac entry triggers a Python 3 lookup of up to 300 releases for the highest complete stable Mac build. Without Python 3, pin a known Mac tag. Invalid checksums or API errors stop installation.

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
