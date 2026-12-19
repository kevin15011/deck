# Verification on macOS

Base `0edc8613`. Local working copy checks use the pinned toolchain, Bun 1.4.0 and the commands in `.github/workflows/ci.yml`. Commands ran through Repowise distill. The tracked source and test paths in the candidate have SHA-256 `592123bdc8ae9dc5a06940acc4d5a993cbb4ec7a25f840452680caee79a79909` over their staged-format Git entries in a temporary index. Documentation is outside this fingerprint.

## Oracles

- `cargo test --locked -p deck2 --lib hybrid_local_correction` failed on the old selector in 25.66 s. Codex chose a fresh handoff for a healthy older adopted correction. The selector table checks the exclusive 80% boundary, mismatched evidence, future timestamps, fresh requests and review isolation.
- `qualified_continuity_uses_native_resume_and_only_confirmed_absence_reseeds` exercises the Codex transport with an adopted 100k-input attempt and no injected bound. The fixture requires resume for a compatible turn, a new thread at high occupancy or forced fresh, and a single replacement only for confirmed missing history. Mismatched acknowledgments and transport loss must not dispatch.
- The ACP restart fixture caught a regression when explicit recovery was disabled (8 passed, 1 failed in 38.80 s). Preserve confirmed absence recovery for existing explicit requests, record the refused override and verify automatic requests separately. The ambiguous response fixture forbids a replacement session and any prompt.
- `bun test frontend/src/app-navigation.test.tsx -t 'confirmed submission'` reproduced the touch focus failure on the base in 2.61 s. Touch and desktop passed in 4.67 s after the fix. A temporary touch harness ran six Chromium and WebKit checks in 8.60 s, including delayed acknowledgments with a new draft. Unit tests protect receipt ownership, image-only submissions, repeats, session switches and unrelated focus.

## Review and corrections

Quality identified two native protocol issues and a Linux fixture mismatch. Both regressions failed in 30.71 s with `cargo test --locked -p deck2 --lib -- hybrid_local_correction qualified_continuity_`. A qualified Codex model alias did not resume, and a contradictory result plus missing-session error allowed replacement. Both transports now check for contradictory fields before classifying absence. The Linux test now uses the same profile location as its isolated runner. This path was checked by source only.

The first full Rust run (145.59 s) exceeded the existing Antigravity tool description size budget. The shorter delegation guidance preserves the limit. The independent review also requested button and final telemetry checks. The browser suite now uses a delayed acknowledgment and an actual tap in addition to direct form submission.

## Checks

- `cargo test --locked -p deck2 --lib -- session_continuity:: qualified_continuity_ resumes_claude_member resumes_adopted_investigation agy_member_ambiguous_resume agy_acp_normal_entrypoint agy_resume_requires_specific_session_loss agy_member_automatic_resume` passed 10 tests in 39.17 s.
- `bun run typecheck` passed in 4.94 s. `bun test frontend/src` passed 291 tests in 33.89 s. `bun run build` passed in 0.61 s.
- `python3 -m unittest discover -s scripts -p 'test_*.py'` passed 19 tests in 6.72 s.

- `cargo test --locked -p deck2 --lib -- session_continuity:: qualified_continuity_ resumes_claude_member resumes_adopted_investigation agy_member_ambiguous_resume agy_acp_normal_entrypoint agy_resume_requires_specific_session_loss agy_member_automatic_resume lead_roster_and_delegate_inventory resume_rejection_distinguishes` passed 12 focused tests in 36.06 s after review. These include the compact delegation schema, alias, ambiguous envelope and missing-session cases.
- `bun run typecheck` passed again in 6.39 s and `bun test frontend/src` passed all 292 tests in 35.89 s after adding the tap. Browser production code is unchanged from the web build.
- Two temporary offline variants of `scripts/session-waiting-policy.cjs` drove `target/debug/deck` through the HTTP scheduler, with a Codex wire fixture emitting token events before turn completion. The three-attempt run took 5.15 s. The six-attempt run took 3.65 s and confirmed start, resume, fresh after high occupancy, fresh after compaction, resume after recovery, and forced fresh. The fixture used a qualified model alias. The oracle was the ordered member wire log, without directly editing attempt state.
- `cargo test --locked -p deck2` passed in 223.75 s with 1,058 passed and 13 ignored, excluding duplicate nested subprocess results. The independent rerun of the 12 focused tests with `--test-threads=2` passed in 22.42 s.
- The local debug host used in the command journeys has SHA-256 `26b0ed71dd2d7de1eb69199b9e54097940cdc081c17d8f134fa7ada0f3b31e99`. Source identity and `git diff --check` were rechecked after the full run.

Runner transport checks use local fixtures. No live provider cache hits, physical phone keyboard, Linux host or installed release were measured by these checks. OpenCode still starts members with a fresh handoff.
