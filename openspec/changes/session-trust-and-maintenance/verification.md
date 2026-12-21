# Session trust and maintenance verification

The [joint verification record](../member-permission-reliability/verification.md) contains the candidate, test evidence, review and limitations for both changes.

## Observations and choices

- The settings path now renders the existing maintenance service from Agents & tools. An installation is identified by the host, the project revision, and the installation revision. A native updater, an npm update, a manual handoff and a managed installation have different actions. Preparing a command does not execute it. Opening settings never starts an update.
- The old Codebase Memory error was emitted for every nonzero exit. It cannot identify the original failure stage. The new path distinguishes download, installation and verification, classifies known diagnostics without forwarding raw installer output, and uses the checked release for the script, archive and checksums. GitHub returns a tag with a leading v. The installed executable reports a numeric version. The installer gets separate temporary configuration and a short runtime path.
- The [official installer](https://github.com/DeusData/codebase-memory-mcp/blob/v0.13.0/install.sh) accepts the directory, download URL and skip-config settings. The upstream installer owns checksums, maintenance and activation. The Darwin ARM64 download for v0.13.0 matched the published SHA-256 c4ec889c02b6d002173090ac12edd4e4070186b09375650bdf42336be63093ba. This checks distribution consistency. No real updater was run.
- The [official Context Mode npm package](https://github.com/mksglu/context-mode) supplies the standalone command. Deck uses npm install -g context-mode@latest for an explicit fresh install with a user-local prefix. A confirmed update pins the checked package version. Earlier CLIs can enter server mode on --version, so detection verifies the package name, bin mapping and version without starting the CLI. Existing installations outside this prefix remain under their original manager. A runner plugin cannot stand in for the CLI.
- The new-session dialog defaults to continuing without trust, consumes a grant once and refreshes workspace evidence on an uncertain reply. It never turns on YOLO. Trust is a separate persistent project change and can succeed even when the subsequent session creation fails.
- Web terminals ignore valid legacy opt-outs, including for eligible paired devices. Legacy disable writes cannot terminate shells. Invalid state still fails closed. Web previews already have no availability setting. Sharing a port still requires a user action and an eligible transport. The separate dictation Live preview control protects the choice to upload audio only upon Stop.

## Combined local installation on macOS arm64

The tested working tree was a84da0af2cab4f389dc27147d017abda8a58d917 over 7971c2b51bd33efb6f315f314584dab9b6f18e1e before this note. The SHA-256 digest of staged entries in a disposable index for crates, frontend, scripts and root build manifests was b8a778814f194dfebff99b8cfba120292d58abd9816ca486c1c3cc66ed7f2582. Rechecking during release produced the same tree and input digest. The working tree includes local runner startup and usage changes. The signed-update implementation matches the base.

The combined branch initially failed the dangling preference test with HTTP 409 instead of 200. The UI suite initially imported two removed configuration methods. Recovery now requires an explicit local repair of invalid state with terminals enabled. A valid opt-out cannot disable terminals. Remote clients cannot repair the preference and a forced disable cannot terminate shells. The focused browser fixture passed 9 tests in 5.03 s. Review found no blocking integration issue. A transient failure checking repair eligibility can require reopening Terminals.

| Command or check | Result and scope |
| --- | --- |
| bun test frontend/src | 264 passed in 34.47 s, including terminal access and session UI |
| bun test crates/host/bridge/claude-usage.test.ts | 15 passed in 19.51 s, validating usage accounting |
| python3 -m unittest discover -s scripts -p 'test_*.py' | 19 passed in 5.94 s |
| bun run typecheck and bun run build | Passed in 5.74 s and 0.62 s |
| cargo test --locked -p deck2 --lib -- terminal::tests:: agy_member_ effective_inspection_respects member_inspection_binds member_shell_reviews qualified_continuity_uses mcp_startup_ claude_sdk_startup unknown_codex_turn_preserves_partial_output_and_dispatches_queued_input_once login_completion_cancellation updater:: stopped_codex_member_releases | 41 passed in 56.01 s. Checks local repair, permissions, runner startup, continuity and update policy |
| cargo test --locked -p deck2 | 1,046 passed, 13 ignored, zero failures in 292.04 s with four test threads and background update checks disabled |
| node scripts/dictation-compat.cjs target/debug/deck and node scripts/dictation-browser.cjs target/debug/deck | Passed in 6.11 s and 32.16 s. Checked isolated settings, input integrity, permissions and upload behavior |
| ./scripts/build.sh | Passed in 104.58 s with 11 compiler warnings. Bun 1.4.0 and locked release compilation |
| node restart-darwin.cjs dist/deck2 | Disposable adaptation of scripts/application-restart.cjs using lsof for executable inode checks in place of Linux procfs. Initial temporary state creation failed the private-directory check. Explicit mode 0700 passed in 16.39 s. Cancellation sent no requests, busy and stale requests failed, and one confirmed restart loaded the new executable while preserving authentication |

The local release 2.4.0 build 2286df1f-e067-46f4-aaf3-1c71ebf90378 replaced the installed executable atomically. Both dist/deck2 and ~/.local/bin/deck passed codesign --verify with an ad hoc signature and matched SHA-256 fd37035745611080c6c9d6c10a46a80eb508daa4b313d7a582672dbdf1098bf7. Live activation was deferred because work was running and queued. Provider behavior outside the tested fixtures and real upgrades of third-party tools remain unverified.
