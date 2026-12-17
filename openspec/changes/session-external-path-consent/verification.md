# External path verification

## Current cross-runner candidate

The separate location consent flow is retired. The initial cross-runner source manifest on 2dd3d7d4 is c887b023310b50d6bd6a53b2887c4610018092b73467bdee09fc9b0755079152. Lead verified all 29 entries in the working tree and isolated build snapshot. The implementation tests initially reproduced a linked write under ACP YOLO, a redundant OpenCode prompt, missing Codex file permissions, rejection of an assigned sibling file and an unprotected Claude read. The fixtures check the actual permission response or scoped read, deny role escalation and mismatched targets, and keep native tool approvals distinct from location checks.

The first independent review identified four issues on 584dd2f3. Lead inspected their fixes for private home paths, host state and temporary files, ACP Lead YOLO checks, and equivalent absolute and relative path evidence. On macOS, the AGENTS.md focused command `cargo test --locked -p deck2 --lib -- external_path claude_sdk_member_assignments_and_outcomes claude_sdk_lead_yolo_permissions_and_process_reuse` passed 14 tests in 13.16s. The isolated scripts/build.sh steps `bun run typecheck` and `bun run build` passed in 4.14s and 0.10s. `bun test frontend/src` passed 221 tests in 11.97s. `python3 -m unittest discover -s scripts -p 'test_*.py'` passed 19 in 4.34s.

Provider tests use local fakes. No live user project or provider session was used. Linux Antigravity filesystem isolation can still hide targets after ACP permission. Native sandbox limits, normal tool approvals, explicit denies, assigned read scopes and exclusions for unbounded searches remain applicable.

## Final path policy revision

The full AGENTS.md suite on c887b023 passed 944 tests with 13 ignored in 262.36s. Independent review found that host state under aliases needed a canonical ancestor check, trailing slash and dot variants could conceal workspace symlinks, and invalid Codex batches retained partial endpoint pins. The Lead reproduced the link and parent-alias behavior on macOS. The Codex helper has one production caller in native/prepare.rs which already checks profile, role and trust. Permission binding and delivery validate target identity in permission_policy.rs.

The revised manifest is e2c0a38903c0e96e1caf53de8c206bb1820a502bf0a8bb2ff229826d9cdcec02 on 2dd3d7d4. The six affected files were reviewed against the previous snapshot. Five regression cases initially failed. The corrected checks reject aliased protected paths and partial reusable grants while permitting ordinary directories and valid multi-file operations. The Lead independently repeated the same focused command above (19 passed in 72.50s including compilation) and Python suite (19 passed in 4.29s). The bridge and frontend inputs were unchanged.

The AGENTS.md release gate `cargo test --locked -p deck2 --no-fail-fast` ran on the isolated e2c0a389 snapshot with the shared repository target. It passed 949 tests with 13 ignored across 17 suites in 219.14s. The installed daemon remained untouched during verification.

## Combined release candidate

The final source manifest on 2dd3d7d4 is fe362135a30a9c654ea4f8dc33da295195a39f8223861aa9ba1aef01a12fb0f1. The additional change projects known Codex failure categories into existing receipt details. A completed member task retains its report if the Lead stops before sending a final response. No queue policy or permission behavior changed in this follow-up.

The initial fixture reproduced the generic diagnosis. An isolated probe of the installed Codex 0.177.4 app-server error schema also reproduced the missing cyberPolicy classification. The final checks distinguish a policy stop from an authentication issue, omit raw provider text, keep terminal evidence ahead of correlated non-retry notifications and ignore unrelated errors. A simulated Lead obtains the member result and then fails with partial text. The fixture asserts exactly one dispatch of the next queued user input and one retained member attempt, both live and after reopening the host store. No interrupted turn is replayed.

On macOS arm64, the AGENTS.md command `cargo test --locked -p deck2 --no-fail-fast` passed 952 tests with 13 ignored in 223.67s across 17 suites. The separate `cargo test --locked -p deck2 --lib -- codex_failure_` rerun passed all three tests in 2.57s. The Python checks passed 19 in 4.04s before the last single-category change. Frontend and SDK bridge inputs match the earlier checked snapshot.

The scripts/build.sh release step `cargo build --locked -p deck2 --release --bin deck` passed in 82.68s. The 11 warnings referenced unchanged files. The isolated Playwright checks of the packaged executable passed in Chromium (7.09s) and WebKit (7.24s). Both checked application settings, disabled remote intent on a disposable host, idle runner controls and editing via touch. The temporary host observed an occupied port. The live Tailscale route on 443 returned HTTP 200 before and after installation.

Build 86bf6f2a-4fe8-40cb-bf5b-2f03621bb487 passed macOS signature verification. The replacements at dist/deck2 and the local installation were staged and renamed atomically per file. Both matched SHA-256 67e6876a892473987d62c81d4791719a6c7ef81af506bd42101b8ab4036d61c5. The earlier executable remained mapped by the active daemon. Activation and live provider behavior were not tested.

## Antigravity member follow-up

The original failing member recorded two completed reads and five failed reads. The earlier diagnostic flag identified at least one declined permission but did not retain arguments or associate that flag with a particular read. The exact historical cause cannot be established. A real Antigravity review on the prior daemon read four specified source files and returned a report. That run did not exercise the new implementation.

The isolated ACP fixtures reproduced rejection of equivalent absolute and relative paths and null optional fields. The corrected member file-read path continues to reject conflicting targets, malformed non-null values, protected paths and links. Tests distinguish denied reads, failures after permission, unmatched updates and reads without a terminal status. No report is synthesized for an empty response.

The companion subscription quota fixtures use a Codex Lead and an Antigravity member. A held probe allows queued input to complete. The empty-report case uses a positive context observation but verifies the subscription percentage against the separate fake host query. The second review found that a delayed refresh could be lost. Regression tests initially failed with a busy probe and an extended deadline. Both passed after moving consumption of the pending request under the admission locks and notifying the waiting worker after cleanup.

The combined macOS source manifest is 769f4cf31813ebacb656f577be88d11201af00e4258b1286917cfe49b690e44b. The Lead independently ran `cargo test --locked -p deck2 --lib -- agy_member_rejects_empty_reports agy_member_external_path_without_consent member_quota quota::tests::` (9 passed in 4.13s) and the scripts suite (19 passed in 4.53s). The first full run had one unrelated skill registry lock failure. That test passed alone. Repeating `cargo test --locked -p deck2 --no-fail-fast` with the same four test threads passed 954 tests with 13 ignored in 193.25s. No changes to the skill registry were made.

The release build completed in 82.18s with 11 warnings in unchanged files. The packaged temporary-host smoke tests passed on Chromium (8.31s) and WebKit (6.51s). They covered startup, settings, maintenance and touch editing. The quota and read regressions used fake ACP and quota services. Build e125fc18-3743-4ec7-ae8a-ddaad31bf7fa passed signature checks at both installation paths with SHA-256 9624c37811d6f700447e1d53c465abd9dc8d4c5a3c1df3f5cfe55fe3369d67ec. The running host retained its previous executable and served HTTP 200 over Tailscale after installation. A live review with the new executable and a live subscription reading remain unverified until activation.

## Historical consent build (superseded)

## Evidence

The source manifest covers the 21 modified files plus crates/host/src/external_path.rs on 2dd3d7d4. The Lead reproduced manifest 4c8c6cfb before verification. The final manifest is 8f6f6e15e2f1aa9e2cb73ba0b7930a203239a469ae62930605184596183eb6d9 after scoping the Linux process filesystem check to Linux. Tests used the shared Cargo target and disposable projects. No active user session was used as a test fixture.

The original ACP test returned a negative native reply without presenting a decision. The argument tests also failed on a valid single-file search and a read with a byte offset. The final checks exercise the native replies, including reuse by a different eligible agent after reopening the host. A changed inode, a denied operation or a failed native write must never activate a durable approval.

The first independent review identified six issues. The Lead inspected the revised adapters and repeated the tests independently of the implementer. A follow-up Antigravity review ended with a denied tool permission and no report. It provided no evidence of approval.

| Check | Evidence |
| --- | --- |
| Concurrent requests | A live follower is admitted separately after withdrawal or single-use approval. A covering directory grant releases a waiting child. A concurrent denial remains shared. |
| Restricted directories | Direct directory listings and eligible child reads are supported. Recursive tools that cannot constrain descendants are excluded. |
| Runtime state | The aliased SQLite fixture checks database, journal, launcher credentials, enclosing directory and safe sibling. |
| Delivery | An abandoned reply remains unusable after reopening the database snapshot. Both adapters delay recording delivery until the native write succeeds. |
| Arguments | Tests include bounded offsets, long worktree names, edit variants, contradictory path evidence and read-only roles. |
| Stale approvals | A replaced file fails both approval types. Previously recorded responses still support idempotent retries. |

## Checks

Commands follow AGENTS.md, .github/workflows/ci.yml and scripts/build.sh. Times are wall clock on Apple Silicon.

- `cargo test --locked -p deck2 --lib -- external_path claude_sdk_member_assignments_and_outcomes` passed six tests in 12.97s on 4c8c6cfb. The first full Rust run passed 937 tests with 13 ignored in 265.95s.
- `bun run typecheck` passed in 4.22s. `bun run build` passed in 0.12s. `bun test frontend/src` passed 222 tests in 12.59s using Bun 1.4.0.
- `python3 -m unittest discover -s scripts -p 'test_*.py'` exposed a Linux path literal in shared code. All 19 tests passed after isolating that check, in 4.34s.
- A disposable Playwright harness rendered the real Review component with a simulated host offer and production stylesheet. Chromium and WebKit sent the host scope ID only with session approval. Deny, single use and session approval each fit their tested touch widths of 320, 360 and 390 pixels. The six cases took 6.01s.
- `cargo test --locked -p deck2 --no-fail-fast` on the final manifest passed 937 tests with 13 ignored in 213.80s. The run included the fake ACP and Claude SDK flows and queued work after restart.
- `cargo build --locked -p deck2 --release --bin deck` completed in 83.58s. Signature verification and isolated host checks passed. Chromium and WebKit opened the packaged workspace and exercised mobile editing in 6.65s and 6.61s respectively.

## Local delivery

Build `aea9b44e-2b46-486d-9a8c-b20345591451` was installed atomically per destination. The SHA-256 of both dist/deck2 and the local executable was `076a2ecb1b1ce604dda8b8d27906e283606405182e3e614241ed6f79cf7b78f8`. The running daemon was preserved. The Mac received HTTP 200 over managed Tailscale HTTPS before and after installation. The new executable takes effect on the next restart.

## Boundaries

This change applies to eligible explicit absolute paths in the Antigravity and Claude adapters. Antigravity member access is limited to macOS. Directory grants originate from supported direct listings. Claude can reuse eligible child reads but cannot request unbounded external directory searches. Codex, OpenCode, shell policies and provider sandboxes retain their existing contracts. Existing unrestricted modes are unchanged. File creation and writing an existing file have distinct identity checks. File replacement can require another approval. The provider may reject an operation or the filesystem may change between final validation and use. Live provider behavior and Linux execution were not tested.
