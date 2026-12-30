# Linux-only Automated Releases and Local macOS Publishing

## Why

GitHub-hosted macOS runners have become a recurring reliability and capacity bottleneck for Deck 2 CI and releases. At the same time, development happens across both Linux and Apple Silicon macOS, and a Mac is not always available when shipping a Linux release. Blocking Linux publication on macOS availability slows releases, while publishing a Linux-only GitHub `latest` release currently causes macOS self-update checks to fail with HTTP 404 and breaks unpinned `scripts/install.sh` installs on macOS.

## What changes

- Restrict GitHub Actions CI (`.github/workflows/ci.yml`) and automated Release publication (`.github/workflows/release.yml`) to GNU/Linux x86-64 (`linux-x64` / `x86_64-unknown-linux-gnu`), publishing Linux releases automatically as `--latest` with four assets (`deck_<tag>_linux-x64`, `deck-update-x86_64-unknown-linux-gnu.json`, `.sig`, and `checksums.txt`).
- Add a reproducible local Apple Silicon macOS verification, signing, checksum-merging, and publishing workflow (`scripts/release-macos.py` + merge support in `scripts/release-manifest.py`) that attaches `darwin-arm64` assets to an existing published release tag using the local Ed25519 private key without overwriting Linux artifacts or changing `--latest`.
- Update the Deck host self-updater (`crates/host/src/updater/service.rs`) and bootstrap installer (`scripts/install.sh`) so macOS clients gracefully discover the newest published stable release carrying `aarch64-apple-darwin` / `darwin-arm64` assets whenever GitHub's `--latest` release is Linux-only, while failing closed on partial metadata, invalid signatures, or explicit pinned versions.
- Update `AGENTS.md` and `docs/releasing.md` (and `README.md` install wording where needed) so operators and AI agents follow the Linux-automatic / macOS-local release contract.

## Impact

- GitHub Actions consumes zero macOS runner minutes on PRs, `main`, and releases.
- Linux releases publish immediately and independently of macOS availability; macOS can skip intermediate versions and publish directly to any existing stable release tag (typically the latest).
- Existing macOS binaries built before this change still query `/releases/latest/download/deck-update-aarch64-apple-darwin.json` and will report a metadata error while `latest` is Linux-only until upgraded or until `latest` receives macOS assets.
- Repository operators must ensure GitHub branch protection does not require the removed `verify-macos` check, published releases remain mutable so local macOS assets can be attached, and the Ed25519 signing PEM is available on the publishing Mac.
