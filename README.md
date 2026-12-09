# Deck v2

**One workspace for your coding agents and the work they do together.**

Deck runs a Developer Team across Codex, Claude Code, Antigravity CLI, and OpenCode. Work from a browser, assign a runner and model to each team member, and follow delegated tasks, approvals, and results in one session. The `deck` CLI and web workspace ship as a single Rust binary with the browser assets embedded.

[Releases](https://github.com/kevin15011/deck/releases) · [Product catalog](docs/product-catalog.md) · [Deck 1 migration](docs/migration-parity.md)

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

Install the latest stable Deck v2 release on GNU/Linux x86-64 or macOS Apple Silicon. The installer verifies the SHA-256 checksum and installs to `~/.local/bin/deck` by default.

```sh
curl -fsSL https://raw.githubusercontent.com/kevin15011/deck/main/scripts/install.sh | bash
```

To install a specific release from [Deck releases](https://github.com/kevin15011/deck/releases):

```sh
curl -fsSL https://raw.githubusercontent.com/kevin15011/deck/main/scripts/install.sh | bash -s -- --version v2.0.0
```

To build from source, install Bun 1.4.0 and have C and C++ compilers, a linker, CMake, Make, and curl available. The bootstrap script prepares the repository-local Rust 1.92.0 toolchain.

```sh
git clone https://github.com/kevin15011/deck.git
cd deck
./scripts/bootstrap.sh
./scripts/build.sh
./dist/deck2 build-info
```

The build script compiles the web workspace, embeds it in the release binary, and verifies the binary before replacing `dist/deck2`. Use `./dist/deck2` from the checkout or put that binary on your `PATH` as `deck`.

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

In **Settings → Dictation**, download and select the model on your Deck host. Both release binaries include Whisper, and the browser can show completed phrases as you speak. Stop to add the transcription to your draft. Deck leaves the draft open for editing.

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
