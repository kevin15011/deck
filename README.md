# Deck v2

**One workspace for your coding agents and the work they do together.**

Deck runs a Developer Team across Codex, Claude Code, Antigravity CLI, and OpenCode. Work from a browser, assign a runner and model to each team member, and follow delegated tasks, approvals, and results in one session. The `deck` CLI and web workspace ship as a single Rust binary with the browser assets embedded.

[Releases](https://github.com/kevin15011/deck/releases) · [Product catalog](docs/product-catalog.md) · [Deck 1 migration](docs/migration-parity.md)

OpenCode sessions require 2.x. See [upgrading and verifying OpenCode](docs/opencode-v2-parity.md).

## What you can do

| Capability | How it works |
| --- | --- |
| **Multi-runner orchestration** | The Lead can delegate investigation, implementation, and verification to specialists using the configured runners. Sign in to each runner using its native login. |
| **Session continuity** | Reopen a conversation with its history and supported native context. Queue your next turn while work is running. When Deck confirms an interrupted attempt has stopped, it can dispatch the next queued turn without replaying the interrupted one. |
| **Standalone skills** | Browse the catalog in **Settings → Agents & tools → Standalone skills**. Install or uninstall individual skills or use the bulk controls. The destination list shows where each copy lives, including legacy Deck 1 installations. |
| **Remote access** | From **Settings → Application → Connect phone**, pair a browser on your Tailscale network using a QR code or pairing code. |
| **Signed self-update** | With a signed release feed configured, **Settings → Application** verifies update signatures before installation. A supervisor health-checks the restarted host and automatically rolls back if it fails. |
| **Deck 1 migration** | Preview and import supported history and assets, review runner integration changes, and clean up legacy files from **Settings → Application → Migrate from Deck 1**. |

## Install

Install the newest available stable Deck v2 build for GNU/Linux x86-64 or macOS Apple Silicon. Linux releases can ship first. When the latest release lacks a Mac build, the installer uses Python 3 to find a compatible release. The installer verifies the SHA-256 checksum and installs to `~/.local/bin/deck` by default.

```sh
curl -fsSL https://raw.githubusercontent.com/kevin15011/deck/main/scripts/install.sh | bash
```

To install a specific release from [Deck releases](https://github.com/kevin15011/deck/releases):

```sh
curl -fsSL https://raw.githubusercontent.com/kevin15011/deck/main/scripts/install.sh | bash -s -- --version v2.0.0
```

To build from source, install Bun 1.4.0 and have C and C++ compilers, a linker, Make, and curl available. The bootstrap script prepares the repository-local Rust 1.92.0 toolchain.

```sh
git clone https://github.com/kevin15011/deck.git
cd deck
./scripts/bootstrap.sh
./scripts/build.sh
./dist/deck2 build-info
```

The build script compiles the web workspace, embeds it in the release binary, and verifies the binary before replacing `dist/deck2`. Use `./dist/deck2` from the checkout or put that binary on your `PATH` as `deck`.

Standalone source builds check GitHub for signed stable releases at startup and every six hours. Download and activation are manual. Activating an update replaces your local executable. Start the host with `DECK_UPDATE_DISABLED=1` to disable automatic and manual checks. See [update configuration](docs/releasing.md#update-discovery).

## Start Deck at login

On a fresh install of a release with login support, the verified installer registers Deck for the next macOS GUI login or Linux systemd user session. Deck starts without opening a browser. Run `deck open` to reconnect. To opt out during installation, pass `--no-autostart` to the installer.

Existing manual installations stay manual. After upgrading to a supported release, run `deck autostart enable` to enroll. If you already use a custom state directory, use `deck autostart enable --state-dir "/absolute/path"` on first enrollment. The registration keeps that path across upgrades. Use the same `--state-dir` with `deck open`, `deck serve` and `deck stop`.

| Command | Effect |
| --- | --- |
| `deck autostart status` | Check the saved preference, registration files and user manager availability. |
| `deck autostart disable` | Remove future login startup while leaving current work running. The preference survives updates and reinstalls. |
| `deck autostart enable` | Enable future login startup. |
| `deck autostart repair` | Recreate missing files according to the saved preference. Run this after signing in if the manager was unavailable during installation. |

Registration changes take effect at the next user session. If the user manager is unavailable, start Deck manually with `deck serve`. A deliberate `deck stop` leaves Deck stopped until you start it manually or the next enabled login. Login startup never approves an update.

To uninstall a registered release, let work finish, run `deck stop` if the host is running, then run `deck uninstall`. Deck refuses removal during activation or while the registered state is in use. It preserves session data and leaves login startup disabled. For an existing manual release without a registration record, run `deck autostart disable` first.

## Quick start

```sh
deck serve
deck status
deck open
deck build-info
deck stop
```

- `deck serve` starts the local host in the background and opens the browser. Choose **Add project** and select a directory, or start with `deck serve --project /path/to/project`.
- `deck status` shows the host status and address. `deck open` reopens the workspace with a fresh browser login. If the desktop opener fails, `deck open --print-url` provides a private, one-use link.
- `deck build-info` prints the executable's build identity. `deck stop` requests a graceful shutdown. Use `deck serve --foreground` to run an attached host.

Deck serves the local workspace on authenticated loopback. Its default state directory is `${XDG_STATE_HOME:-$HOME/.local/state}/deck2`. For an isolated workspace, use the same explicit `--state-dir` with the host commands.

## Local dictation

Dictation is optional and starts disabled. Your browser records the audio, even on a paired phone. With **Live preview** on, short audio windows go to the Deck host while you speak. This reloads the model for each preview. Turn it off in Handy settings in Deck to reduce host work or to keep audio in the browser until you stop. When you stop, the host transcribes the complete recording locally. Deck adds the final text to your draft for review and never sends the message automatically. Use a secure browser connection and allow microphone access on the recording device.

1. Open **Settings → Agents & tools → Handy** on the **Deck host**. If **Install Handy** is available, confirm the download to `~/Applications` through your existing [Homebrew installation](https://formulae.brew.sh/cask/handy). This action requires local management access and a Homebrew version that supports installation without elevation. You can close Settings during installation. Keep the browser tab open and choose **Refresh** when you return. Deck leaves existing installations and updates alone. You can also [install Handy manually](https://github.com/cjpais/Handy/releases) under the account running Deck.
   - **Apple Silicon macOS** — Use the Homebrew cask or drag Handy.app from the DMG into Applications or `~/Applications`.
   - **Linux x86-64** — Use a native package or an executable AppImage. If FUSE is unavailable, set `DECK_HANDY_CLI` to the extracted AppRun launcher.
   - **WSL 2** — Install the Linux version inside Deck’s distribution and check that WSLg can open Handy there.
2. Choose **Open Handy** for a trusted app in either macOS Applications folder or a graphical Linux session with `~/Applications/Handy.AppImage`. For other locations and Linux packages, launch Handy manually on the host. In Handy, go to **Settings → Models** and download and select a model. For Spanish, try Parakeet Ultra if the catalog lists Spanish support. Handy manages model downloads, language, translation and acceleration. Its file transcription command requires an installed model.
3. In **Settings → Agents & tools → Handy**, enable Handy and choose **Refresh**. **Follow Handy** uses its current selection each time. You can also select a downloaded model just for Deck. Run **Test** to check processing with synthetic audio. Use a real recording to judge speech accuracy.

If discovery fails, set `DECK_HANDY_CLI` in the Deck host service environment to one absolute executable path without arguments. On macOS, point inside the app bundle to the executable. An invalid override blocks automatic discovery. Correct or remove it and restart the service.

On Linux and WSL, the service needs access to your graphical session even for file transcription. After a reboot, sign in, check that Handy opens and restart Deck in that session if needed. Without a display, only dictation is unavailable. After moving Handy, resolving missing libraries or changing models, use **Refresh** and **Test** again.

Previous Deck model choices do not configure Handy. To reclaim space voluntarily, use **Preview cleanup** under **Legacy dictation files** and review the files and sizes before confirming permanent deletion. Disabling dictation leaves Handy and its models installed.

## Migrate from Deck 1

Deck v2 uses its own state directory. Start Deck v2 on the same host as your Deck 1 installation and open **Settings → Application → Migrate from Deck 1**.

1. Review the import and cleanup preview, including the runner integrations, files to retain, and files to delete. Resolve any blockers shown in the preview.
2. Confirm the migration when you are ready. Deck imports and verifies supported chats and assets before applying the selected integration changes and permanently deleting the listed files. The confirmed cleanup automatically removes the legacy frontend-design skill copies listed in the preview.
3. To remove other legacy standalone skills, open **Settings → Agents & tools → Standalone skills**. Look for the **Deck 1** badge and the installation path. Use **Uninstall** for an individual skill or **Uninstall installed** for all eligible installations, including Deck v2 copies. Review the reported outcomes for any preserved entries.

See [Migration coverage and recovery](docs/migration-parity.md) for details.

## Develop and test

The Rust workspace lives under `crates/`. The React and TypeScript workspace lives under `frontend/`, with its package manifest and Bun lockfile at the repository root.

```sh
source scripts/env.sh
bun install --frozen-lockfile
npm run typecheck
bun test frontend/src/standalone-skills.test.tsx
cargo fmt --all --check
cargo test --locked -p deck2 --lib native::
```

The standalone skills test uses Playwright Chromium. Set `DECK2_CHROMIUM` to an existing Chromium executable or run `bunx playwright install chromium` to install the version the test expects.

Run focused tests during development. Before publishing, run `cargo test --locked -p deck2` and keep the full Rust suite within the five-minute budget, including incremental compilation. Share one Cargo target directory across builds and tests, wait for any active Cargo job, and retain the cached build artifacts between tasks. The repository config puts test temporary files in `/dev/shm`; see [AGENTS.md](AGENTS.md) for cache limits and cleanup rules.
