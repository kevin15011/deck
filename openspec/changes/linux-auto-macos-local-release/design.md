# Design: Linux-only Automated Releases and Flexible Local macOS Publishing

## Contract Summary

Linux owns GitHub's `latest` release automatically via GitHub Actions. Apple Silicon macOS (`aarch64-apple-darwin` / `darwin-arm64`) is verified, built, signed, and attached locally to an existing published stable `v2.x.y` release tag. macOS may lag behind Linux and skip intermediate versions (for example, jumping from `v2.6.0` directly to `v2.8.0` without building `v2.7.0`).

## 1. GitHub Actions CI and Release Workflows

### `.github/workflows/ci.yml`
- Retain `push`, `pull_request`, `workflow_call`, `DECK_UPDATE_DISABLED=1`, and the full Linux `verify` job (`ubuntu-24.04`).
- Remove the `verify-macos` job completely.

### `.github/workflows/release.yml`
- Keep repository check (`kevin15011/deck`), stable version validation (`scripts/release_version_check.py`), `main` ancestry check, reusable Linux CI (`verify`), and build/sign job separation.
- Remove the build matrix and all macOS build/sign/upload steps; build only `x86_64-unknown-linux-gnu` (`linux-x64`) on `ubuntu-22.04`.
- Sign only `x86_64-unknown-linux-gnu` and generate `checksums.txt` using `scripts/release-manifest.py checksums --target x86_64-unknown-linux-gnu`.
- Serialize final publication across release refs (e.g., dedicated concurrency group on the `publish` job) and guard against races/reruns:
  - Never overwrite or recreate an existing release that already has local macOS assets.
  - If an identical complete Linux release for the same tag and commit already exists, treat as idempotent success; if conflicting/incomplete, fail loudly for explicit recovery.
  - Avoid marking an older delayed release as `--latest` when a strictly higher stable `v2.x.y` release already exists.
- Publish the four Linux assets:
  1. `deck_<tag>_linux-x64`
  2. `deck-update-x86_64-unknown-linux-gnu.json`
  3. `deck-update-x86_64-unknown-linux-gnu.json.sig`
  4. `checksums.txt`

## 2. Manifest Checksum Merge and Local macOS Publisher

### `scripts/release-manifest.py`
- Preserve existing `public-key`, `package`, and `checksums` CLI behavior and tests.
- Add an explicit merge subcommand (e.g., `merge-checksums`) that:
  - Reads an existing `checksums.txt` and strictly validates every row (`<64-hex-sha256>  <canonical-asset-name>`), rejecting malformed lines, duplicate asset names, wrong tags, or unknown targets.
  - Preserves verified existing target rows (such as `linux-x64`), inserts/updates the target row for `aarch64-apple-darwin` (`darwin-arm64`), and writes deterministic canonical target ordering (`linux-x64` then `darwin-arm64`).

### `scripts/release-macos.py`
CLI interface (Python 3.11+ stdlib + OpenSSL 3 + `gh`):
- `--verify-only`: run local macOS verification checks without building release assets or mutating GitHub.
- `--dry-run` (default when neither `--verify-only` nor `--publish` is given): verify source/environment, run checks (unless explicitly skipped only where documented/safe — default runs full checks), build release binary, probe `build-info`, verify `codesign --verify --strict`, sign manifest locally, validate checksum merge against the remote release, and stage outputs without modifying GitHub.
- `--publish`: execute the full flow and upload assets to GitHub.
- `--tag v2.x.y`: optional explicit stable release tag (defaults to the current GitHub `latest` stable release).
- `--key <path>`: private Ed25519 PEM path; precedence `--key` -> `DECK_RELEASE_SIGNING_KEY_FILE` -> `~/.config/deck-release/ed25519.pem`.

Safety and publication sequence:
1. Preconditions: native `Darwin` + `arm64`, Python 3.11+, OpenSSL 3, Bun, Rust, Apple Command Line Tools, clean git worktree, HEAD matching the peeled tag commit on `origin/main`, and matching `crates/host/Cargo.toml` version. Never discard or reset local work; refuse with actionable instructions on mismatch.
2. Remote release validation: require an existing published, non-draft, non-prerelease release in `kevin15011/deck` (reject immutable releases or missing Linux release assets). Capture release ID and peeled tag commit.
3. Idempotency check **before rebuilding**: if the remote release already contains a complete, valid Darwin asset set (`deck_<tag>_darwin-arm64`, `deck-update-aarch64-apple-darwin.json`, `.sig`, and matching `checksums.txt` entry verified against the trusted public key and matching tag/commit/target), return success without rebuilding.
4. Key validation: reject insecure private-key permissions (world/group readable), never pass PEM contents via CLI arguments, derive the public key via OpenSSL 3, and compare it against the reviewed official publisher public key in `crates/host/src/updater/service.rs` (and `DECK_UPDATE_PUBLIC_KEY` if set). Never trust a public key solely from remote release assets.
5. Local verification (ported from former `verify-macos` CI job):
   - Python unit tests (`scripts/test_*.py`), Bun frozen install, typecheck, frontend tests, frontend build.
   - Short canonical private `TMPDIR` (e.g., `/private/tmp/...`), macOS platform/git/quota smoke tests, `cargo test --locked -p deck2`, and macOS dictation compat/browser checks (without mutating global `xcode-select`).
6. Build & probe:
   - `cargo build --locked -p deck2 --release --bin deck --target aarch64-apple-darwin` (with `DECK_UPDATE_PUBLIC_KEY` set to the verified public key).
   - `codesign --verify --strict` on the release binary before hashing/signing.
   - Probe `build-info` and verify `version`, `target == aarch64-apple-darwin`, `git_sha == commit`, nonzero `build_id`.
   - Sign with `scripts/release-manifest.py package --target aarch64-apple-darwin` and independently verify the detached Ed25519 signature locally before uploading.
7. Remote verification & safe upload ordering:
   - Download remote `checksums.txt`, `deck-update-x86_64-unknown-linux-gnu.json`, and `.sig`; verify Linux signature against the trusted public key and confirm `checksums.txt` Linux digest matches the signed Linux manifest (and retain original `checksums.txt` bytes for recovery).
   - Merge `darwin-arm64` into `checksums.txt` via `release-manifest.py`.
   - Revalidate release ID and original `checksums.txt` asset ID/digest immediately before mutating.
   - Upload in completion-marker order:
     1. `deck_<tag>_darwin-arm64`
     2. `deck-update-aarch64-apple-darwin.json.sig`
     3. `checksums.txt` (via `--clobber`, saving original backup path in error messages if interrupted)
     4. `deck-update-aarch64-apple-darwin.json` (uploaded last as the discovery completion marker)
   - Re-download and verify all seven assets (both manifests, both signatures, both checksum rows, unchanged Linux identity).
   - Never modify `--latest` or create releases.

## 3. Updater Target-Aware Discovery (`crates/host/src/updater/service.rs`)

Preserve the cryptographic verification rules in `crates/host/src/updater.rs`.
- Fast path remains `https://github.com/kevin15011/deck/releases/latest/download/deck-update-<target>.json` (and `.sig`).
- Preserve typed HTTP status codes (`Option<StatusCode>`) in internal fetch errors instead of parsing strings.
- Fallback triggers **only** when all of the following hold:
  1. Target is `aarch64-apple-darwin` (or tested via an internal/injected base URL in unit/integration tests while keeping explicit `DECK_UPDATE_FEED_URL` strictly isolated!).
  2. Feed is the implicit official feed (never when `DECK_UPDATE_FEED_URL` is explicitly configured).
  3. **Both** `deck-update-aarch64-apple-darwin.json` and `deck-update-aarch64-apple-darwin.json.sig` returned HTTP 404.
- Any single missing file (404 on only one of `.json`/`.sig`), invalid signature, invalid JSON, redirect violation, timeout, or non-404 HTTP error remains a hard check error (never masked by fallback).
- Bounded discovery against `https://api.github.com/repos/kevin15011/deck/releases?per_page=100&page=N`:
  - Up to 3 pages (`page=1..=3`), bounded JSON response size, bounded total discovery timeout, `User-Agent: Deck-Updater`, `Accept: application/vnd.github+json`.
  - Respect GitHub rate limits (`403`/`429` with rate-limit headers) without retry storms; return a recoverable error that preserves existing `saved.available`.
  - Filter published (`!draft && !prerelease`) releases whose `tag_name` matches canonical `v2.<minor>.<patch>` and whose asset list contains all four Darwin requirements: `deck_<tag>_darwin-arm64`, `deck-update-aarch64-apple-darwin.json`, `deck-update-aarch64-apple-darwin.json.sig`, and `checksums.txt`.
  - Select the highest candidate by numeric semver (`(2, minor, patch)`), independent of API listing order or publish timestamp.
  - Construct canonical download URLs from the fixed official repository, validated tag, and canonical asset names (treating API output strictly as discovery hints).
  - Fetch and verify manifest + `.sig` through `Feed::verify`, also enforcing `metadata.version == selected_version` and `metadata.url == expected_official_binary_url`.
  - If discovery completes cleanly across all available pages (fewer than 100 items on final page, or highest candidate is `<= running_version` once all pages scanned or bounded):
    - If a valid newer candidate exists, return `Ok(Some(release))`.
    - If all releases were scanned and none is newer than running version, return `Ok(None)` (`up_to_date`).
    - If the 3-page cap is hit with more pages remaining and no newer candidate was proven, return a recoverable incomplete-discovery error so an already-saved candidate is not falsely discarded as `up_to_date`.

## 4. Bootstrap Installer (`scripts/install.sh`)

- Explicit `--version` / positional version: strictly fetch that exact tag. If the platform asset is absent in `checksums.txt`, fail with a clear actionable error (e.g., noting the tag does not include a `darwin-arm64` build yet). Never silently substitute another version.
- Linux default (no version): keep the existing `/releases/latest` redirect -> `checksums.txt` -> binary SHA-256 verification flow unchanged.
- macOS (`darwin-arm64`) default (no version):
  1. Resolve `/releases/latest`, fetch `checksums.txt`, and validate rows strictly.
  2. If `deck_<tag>_darwin-arm64` is present (exactly one valid 64-hex digest), download and install from that tag.
  3. If `checksums.txt` is valid (e.g., contains `linux-x64`) but does not contain `darwin-arm64`, perform bounded target-aware release discovery via `https://api.github.com/repos/kevin15011/deck/releases?per_page=100&page=1..3` parsed with `python3` (strict JSON, canonical `v2.x.y`, non-draft, non-prerelease, complete Darwin asset set, highest numeric semver).
  4. If `python3` is unavailable, fail with a clear diagnostic suggesting installing Python 3 or passing `--version v2.x.y`.
  5. Fetch `checksums.txt` and `deck_<tag>_darwin-arm64` from the selected tag, verify SHA-256 strictly, stage on the destination filesystem, and atomically `mv -f`.
- Fail closed on malformed `checksums.txt`, duplicate digests, digest mismatch, rate limit / API failure, non-HTTPS redirects, or non-regular destination files.

## 5. Documentation & Agent Guidance

- Update `AGENTS.md` with a dedicated section on CI and release policy: Linux-only GitHub Actions, independent Linux releases, local Apple Silicon build/verify/publish workflow via `scripts/release-macos.py`, no intermediate Mac version backfills, key handling hygiene, and honest reporting of pending Mac verification when working on Linux.
- Update `docs/releasing.md` to document the new Linux-automatic + macOS-local release workflow, prerequisites (mutable releases, branch protection without `verify-macos`, local Ed25519 PEM), recovery steps, lag behavior for new vs legacy macOS clients, and `install.sh` behavior.
- Align `README.md` install wording if it currently implies both platforms always receive every `latest` tag simultaneously.
