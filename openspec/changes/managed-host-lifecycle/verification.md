# Verification for issue 55

Base 6d65335a. These checks use isolated test homes, local signed fixtures and simulated browser responses. See docs/releasing.md for the separate platform acceptance gate.

| Boundary | Expected behavior and failure evidence |
| --- | --- |
| Malformed activation journal | Refuse startup before binding. The baseline reached port binding. |
| Uncertain receipt | Admission must return 409 without interrupting ownership. The baseline accepted activation with 202. |
| Manual replacement | An incompatible candidate must never serve. The first implementation invoked serve. |
| Shared installation | A second state must refuse pending replacement. It previously accepted it. |
| Linux registration | Failed enrollment followed by disable must preserve the original foreign link. The first implementation removed it. |
| Pending stop | A waiting command must stay queued through handoff. It previously changed to failed. |
| Browser admission | Repeated stream failure must reveal expired local credentials. The baseline retried without guidance. |
| Update status | A failed or restarting host must remain inspectable without a staged release. The baseline hid the control. |

The protected-risk rerun passed five cases in 14.01 seconds. The opt-in genuine_consecutive_signed_activations test exercised two separate local builds (2.7.0 and 2.8.0) signed with a test key. Each boot must acknowledge its own transaction with a new boot ID and the same parent. These are fixture versions only.

The Chromium recovery scenario checks session selection, saved draft, completed image attachment, font and queued message with zero resubmission. An incomplete upload still requires reselection. A cold login can require deck open. The backend live and cold scheduler fixtures check that the interrupted attempt is never replayed and its successor runs once.

## Cleanup regression

The original cleanup order left a permanent installation fence when interrupted between removing the local journal and removing the installation marker. Both rollback and commit scenarios reproduced the block. The replacement records settlement before deleting the journal. A clean second startup must succeed, while changing the owner directory, executable or journal must keep the fence. The two regressions passed along with the other four transaction tests (0.63 s). Independent cold starts covered rollback, acknowledgment and ambiguous intent twice (2.56 s).

## Local checks

The macOS CI commands were run from the issue branch over 6d65335a. Python unittest discovery passed 25 tests (7.94 s). Bun typecheck passed (3.30 s), bun test frontend/src passed 331 tests (34.14 s) and bun run build succeeded. The two Node dictation scripts passed on the debug host (4.90 s compatibility and 29.07 s browser).

The initial Cargo run with the local zsh shell stopped at five terminal timeouts (134.54 s). On the final library test binary with an isolated home, three of 15 terminal cases timed out under /bin/zsh (8.20 s). Backpressure, pending output revocation and foreground restart were affected. The same 15 cases passed under /bin/bash (0.86 s). No shell preferences were modified. The follow-up below resolves the test harness stall.

Pre-merge source fingerprint dde1c870045fffb96a92367b06e1ab399f8128c491b02cdf8ab6ac907a571e85 (sorted changed paths, NUL then contents, excluding OpenSpec). With SHELL=/bin/bash and six test threads, cargo test --locked -p deck2 --no-fail-fast passed 1,153 tests with 14 ignored in 200.92 seconds. Nested filtered subprocess runs are excluded. The opt-in two-build test ran separately before the cleanup fix. A separate rerun on the final binaries passed ten transaction and registration cases (1.05 s) and the pending-stop handoff case (5.63 s). No real user service or installation was changed.

## Integration with main at 78507dfd

The merged installer initially rejected standalone --no-autostart during platform discovery. The corrected option parser passed all 16 installer tests (13.94 s) and the independent opt-out and lock checks (2.49 s).

The zsh line editor could fill the eight-slot writer queue before the foreground job started. The original restart test timed out in 8.12 s. Four tests now consume prompt output only until foreground activity begins. Queue saturation, scrollback accounting, terminal revocation and process cleanup remain asserted with the existing timeout. The four cases passed ten consecutive isolated zsh runs. A separate isolated /bin/zsh run passed all 15 terminal tests (0.76 s). Production shell handling is unchanged.
