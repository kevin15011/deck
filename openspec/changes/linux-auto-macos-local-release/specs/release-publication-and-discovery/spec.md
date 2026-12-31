# Specification: Release Publication and Target-Aware Discovery

## Requirements

### R1. Linux-only Automated CI and Release
- `.github/workflows/ci.yml` MUST run only Linux verification (`verify`) automatically and MUST NOT invoke macOS runners.
- `.github/workflows/release.yml` MUST build, probe, sign, and publish only `x86_64-unknown-linux-gnu` (`linux-x64`) assets (`deck_<tag>_linux-x64`, `deck-update-x86_64-unknown-linux-gnu.json`, `.sig`, `checksums.txt`).
- `.github/workflows/release.yml` MUST NOT overwrite or destroy existing release assets (including locally published macOS assets) and MUST NOT demote a newer stable release from `--latest` on delayed reruns.

### R2. Local Apple Silicon macOS Publishing
- `scripts/release-macos.py` MUST default to dry-run and require `--publish` for remote GitHub mutations.
- Before publishing, `scripts/release-macos.py` MUST verify native `Darwin/arm64`, clean git worktree, exact peeled tag commit on `origin/main`, matching package version, valid existing Linux publication on the target release, local private key permissions and public-key agreement with the reviewed official publisher key, `codesign --verify --strict`, `build-info` identity, and local Ed25519 signature validity.
- If the target release already contains a complete, verified Darwin asset set, `scripts/release-macos.py` MUST succeed idempotently before rebuilding.
- `scripts/release-manifest.py` MUST provide strict `checksums.txt` merging that preserves verified existing target rows, rejects malformed or duplicate entries, and writes canonical ordering.
- `scripts/release-macos.py` MUST upload `deck_<tag>_darwin-arm64`, `.json.sig`, merged `checksums.txt`, and `deck-update-aarch64-apple-darwin.json` last (as completion marker), re-verifying remote assets afterward without altering `--latest`.

### R3. macOS Updater Resilience When Linux Ships Ahead
- The official Linux feed, explicit `DECK_UPDATE_FEED_URL`, `DECK_UPDATE_DISABLED=1`, and embedded host defaults MUST keep their existing behavior unchanged.
- On the implicit official `aarch64-apple-darwin` feed, if and only if both `deck-update-aarch64-apple-darwin.json` and `.json.sig` at `/releases/latest` return HTTP 404, the updater MUST perform bounded (up to 3 pages of 100) HTTPS discovery against the official GitHub releases list to select the highest numeric stable `v2.x.y` release containing the complete Darwin asset set.
- Partial 404 (one file present, one missing), signature failure, malformed manifest, unsafe redirect, network/server error, and rate-limit responses MUST remain check errors and MUST preserve previously saved `available` candidates.
- Selected fallback releases MUST construct download URLs from the fixed official repo/tag/asset names and pass full Ed25519 + policy verification in `crates/host/src/updater.rs`.

### R4. Installer Resilience When Linux Ships Ahead
- Explicit version flags in `scripts/install.sh` MUST fail closed with a clear message if the requested tag lacks the current platform's asset.
- Unpinned macOS installs MUST use `/releases/latest` when its validated `checksums.txt` includes `darwin-arm64`, and otherwise discover the highest numeric stable `v2.x.y` release containing the complete Darwin asset set via bounded HTTPS GitHub releases API queries parsed with `python3`, preserving SHA-256 verification and atomic replacement.

### R5. Agent and Operator Documentation
- `AGENTS.md` and `docs/releasing.md` MUST document the Linux-only GitHub Actions policy, local Apple Silicon macOS release workflow, independent Linux release flexibility, key security, and operational caveats (branch protection, mutable releases, legacy macOS updater behavior).
