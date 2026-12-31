## 1. Client Discovery (Rust Updater + Installer)
- [x] 1.1 Add failing regression tests in `crates/host/tests/self_update.rs` and `crates/host/src/updater/service.rs` for dual-404 macOS fallback, partial-404 failure, bad-signature refusal, numeric semver ordering, pagination cap, rate limiting, explicit-feed isolation, and preserved saved candidates.
- [x] 1.2 Implement bounded official Apple Silicon fallback discovery in `crates/host/src/updater/service.rs` preserving typed HTTP status codes and all Ed25519/policy checks.
- [x] 1.3 Extend `scripts/test_install.py` and implement target-aware unpinned macOS fallback and fail-closed explicit-version diagnostics in `scripts/install.sh` (including `python3 -I` isolation and stub probe).

## 2. Manifest Merging and Local macOS Publisher
- [x] 2.1 Add strict `merge-checksums` support to `scripts/release-manifest.py` and comprehensive unit tests in `scripts/test_release_manifest.py`.
- [x] 2.2 Implement `scripts/release-macos.py` (`--verify-only`, `--dry-run`, `--publish`, `--tag`, `--key`) and hermetic unit tests in `scripts/test_release_macos.py` covering all verification, idempotency, conflict, `CARGO_TARGET_DIR` pinning, Python 3.11 guard, and upload-order boundaries.

## 3. CI/Release Automation and Documentation
- [x] 3.1 Update `.github/workflows/ci.yml` to remove `verify-macos` and `.github/workflows/release.yml` to build, sign, and safely publish Linux-only (`linux-x64`) releases, with workflow structure tests (`scripts/test_release_workflows.py` + `scripts/release_publication.py`).
- [x] 3.2 Update `AGENTS.md`, `docs/releasing.md`, and `README.md` to document the new policy, recovery steps, and workflow.

## 4. Verification and Independent Review
- [x] 4.1 Independent quality review completed (no critical/high defects; medium Q-01/Q-02 and low Q-03..Q-05 fixed with red-green regression tests and verified across 45 Python tests, `bash -n`, and `git diff --check`).
- [x] 4.2 Linux verification completed (`python3 -m unittest` 45/45 in 24.28s, `bash -n`, `git diff --check`, `bun run typecheck`, `updater::` 5/5 in 0.06s, `self_update` 7/7 in 11.29s, `--lib` 1019/1026 + 7/7 rerun in 32.34s). Native Apple Silicon dry-run/codesign and GitHub branch-protection/immutability settings remain pending on real Mac / GitHub settings.
