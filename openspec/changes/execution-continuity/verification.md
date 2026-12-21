# Execution continuity verification

The baseline was `9381c467` on Linux. The full gate used source tree `dbd4743efe4625e72fd840088dc3c5322cf32749` from a temporary Git index, including the interrupted work and local files. This identifies the tested workspace before this report and removal of a trailing blank line in context_mode_api.rs. No host was upgraded. The production history was read only.

## Failure evidence and regression oracles

| Boundary | Before | Required observation |
| --- | --- | --- |
| Shared Codex reader | The isolated Tokio reproduction delivered the error after 255 frames, lost the error after 256 and rejected frame 257. Historical occupancy is unknown. | `reader_delivers_bursts_in_order_without_blocking_sibling_or_rpc` checks each numbered frame at 255, 256, 257 and 4,096 plus sibling and RPC progress. Malformed input drains the first 256 frames and retains its cause. Byte and aggregate limits, detached consumers, an overloaded live route and failed unload are separate cases. |
| Persistence | A slow writer can stall consumption. A high persisted delta count cannot establish occupancy. | `health2_sqlite_stall_drains_ordered_burst_and_terminal_once` holds a second SQLite write transaction for 350 ms, emits 2,048 distinguishable deltas, a null-turn hook and completion. Text order and one dispatch must both hold. |
| Delegation | Events 854567–854580 document loss of three running members and four waiting. | `health2_lead_reader_loss_preserves_seven_admissions_and_member_consent` checks both root cancellation values, stable attempts, partial output, member decisions, revocable authority and unsettled slots. It models seven admissions in a test store, without seven live provider sessions. |
| Restart | Review reproduced loss of unsubmitted input if shutdown coincided with a failed version probe. | `health2_shutdown_during_failed_qualification_preserves_fifo` requires the same first attempt after reopen, no prior dispatch and no second claim. `health2_reopen_keeps_only_unclaimed_work_and_rechecks_grants` also checks denial after revocation. |
| Lost acknowledgement | The old test required permanent uncertainty even after process death. | `lost_native_ack_never_reseeds_or_replays_uncertain_input` requires a recorded dispatch, missing acknowledgement, OS proof of process group death and exactly two sends after a distinct new input. Both use one thread and contract generation. |
| Identity and policy | The old member comparison rejected a present null turn. A global preference could change a role fingerprint. | `codex_identity` covers absent, null, invalid, current and foreign fields. Approvals on parked and provisional routes cannot consume a live sibling ID. The scoped role tests retain project and ancestor trust checks. |
| Optional runtime | The pre-fix isolated regression stopped at optional MCP verification. | Same-version replacement retires old inventory. The optional standalone server can be excluded before one dispatch. Directories and version strings do not establish hook execution. |

Independent quality review used isolated runner fixtures. Its last pass on tree `75340611` confirmed the approval and sibling fixes, reproduced the failed-qualification race (7/8 probes), then passed 8/8 probes and 53 reuse cases with a trial fix. The integrated version adds the shutdown regression, handles the post-intent window, rejects late requests to unloaded threads and interrupts a correlated turn if acknowledgement persistence fails. The last advisory edits and the daemon shutdown deadline were checked by the Lead.

## HTTP daemon restart

Run `python3 scripts/execution-continuity.py target/debug/deck` from the repository root. The script launches a private daemon with a temporary state directory, authenticates over loopback and submits two different prompts. A barrier in the fixture app-server holds the first native attempt while the second message is visibly queued. The test never edits a session database.

On tree `2381f5cd` the partial-output shutdown case left a zombie. A second run with a Linux subreaper collected the child after the daemon exited at 15.12 seconds. It had died from signal 9. The normal per-thread retirement deadline and the daemon drain deadline were both 15 seconds. The daemon now gives outstanding workers ten seconds to drain and reserves the last five seconds for escalation and reaping. Escalation uses only owned shared processes during whole-daemon shutdown. The same drain future retains its reservations. Recovered numeric PIDs alone cannot authorize a signal.

All four combinations passed in 48.77 seconds on the final debug binary. Both variants require two distinct attempts, exactly two observed turn starts, a stopped and collected first process, the same native thread, no user cancellation flag, and a completed second response.

| First delivery | Runner lost, daemon stays up | Host stopped with SIGINT and relaunched |
| --- | --- | --- |
| No acknowledgement | Transport failure, no replay | Interruption, no replay |
| Acknowledged, 2,048 deltas | 9,130 characters retained exactly | 9,130 characters retained exactly |

The first probe incorrectly counted non-turn RPCs as messages and assumed the legacy queue pause applied to session mode. The final probe uses the native barrier, a queued receipt and distinct turn payloads.

## Protocol and test coverage

| Runner | Protected contract | Native probe |
| --- | --- | --- |
| [Codex](https://developers.openai.com/codex/app-server/) | Shared JSON-RPC, per-thread and turn identity, provisional requests, route retirement and same-thread continuation | 0.177.3 initialized and supplied the schema used to check nullable fields. The opt-in test recalled a token across two processes on the same thread, rejected a wrong-turn steer and refused a nonexistent context in 18.00 s. |
| [Claude Code](https://code.claude.com/docs/en/agent-sdk/streaming-output) | SDK session and request IDs, control responses and approval ownership | 2.1.337 acknowledged bare SDK initialization. Separate [CLI](https://code.claude.com/docs/en/cli-reference) processes with tools disabled recalled a random marker under the same session ID in 7.36 s. |
| [OpenCode](https://opencode.ai/docs/server/) | Scoped server session, message correlation, settlement and retained uncertainty history | The system 2.4.4 probe timed out. A temporary [1.19.1 server](https://github.com/anomalyco/opencode/releases/tag/v1.19.1) matched the Linux digest enforced by Deck. It passed authenticated local health and retained one noReply marker across two launches in 124.12 s with a longer startup allowance. Provider authentication was unavailable. |
| Antigravity | ACP session updates and request IDs, permission ownership, unexpected cancellation | 1.5.29 returned ACP initialization and capabilities. Sandboxed ACP processes used session/new and session/resume and recalled a random marker with the same session ID in 25.69 s. |

The shared policy applies after native validation. The other adapters do not share Codex's reader. The real runner checks are distinct from the private daemon test. Codex used the existing ignored test on tree `2381f5cd`, before the shutdown escalation change. The other checks used temporary native clients outside Deck. No live runner test reproduced the original seven simultaneous tasks.

## Gates

Commands follow `AGENTS.md`, `.github/workflows/ci.yml` and the opt-in qualification test. Cargo used `scripts/env.sh` and the shared target directory. Commands were run through Repowise where applicable.

| Command | Evidence |
| --- | --- |
| `python3 -m unittest discover -s scripts -p 'test_*.py'` | 19 passed in 17.28 s |
| `bun run typecheck` | Passed in 88.77 s |
| `bun test frontend/src --timeout 30000` | 208 passed, 1,441 assertions in 72.50 s. The default timeout run under contention had 15 failures. |
| `bun run build` | Passed in 3.53 s |
| `cargo check --locked -p deck2` | Passed with 13 warnings in 74.15 s |
| `cargo test --locked -p deck2 --no-fail-fast -- --test-threads=3` | **Failed** in 13 min 45.45 s. 855 passed, 1 failed, 14 ignored. Nested fixture invocations are excluded. |
| `cargo test --locked -p deck2 --lib agy::tests::agy_acp_normal_entrypoint_and_restart -- --exact` | The first retry also exceeded a 15 s subprocess deadline. With child timing observation and a private temporary directory under /dev/shm, the same test binary passed all nine phases in 36.98 s. The normal phase took 12.73 s in that run. A later direct run with the default shared temporary root timed out again. The same executable passed again with a separate temporary root on the same filesystem in 28.91 s. No deadline was relaxed. |
| `--ignored --exact native::continuation_qualification::real_continuation` | Passed separately on the preceding build. The native adapter test does not call the host shutdown code. |
| `python3 scripts/execution-continuity.py target/debug/deck` | All four daemon cases passed on the final build. |
| `git diff --check` | Passed |

## Release limitations

The five-minute Rust gate target remains unmet. The ACP timeout occurred in two consecutive parallel runs. The successful timed run does not establish why the failed runs exceeded their deadline. The full gate was not green. No release was staged or published.

The live provider checks used synthetic text. The private daemon runs used a simulated Codex transport. There was no multi-hour production soak, seven-provider process run, macOS run or restart of the original session. A real shared process failure can interrupt all of its threads. The finite admission budgets cannot recover events that never arrived or were explicitly refused. Diagnostic metadata is supplementary, with first-cause classification and bounded queue samples. It does not provide a complete timing trace, raw identifiers or a guaranteed exit status for every transport.

The [incident inventory](incident.md) records which partial changes predated this work. The separate Context Mode migration, repair, hook verification and other tool lifecycle work remains open. Nothing in this verification claims an installed package was the one loaded by a runner.

## Busy Codex Lead and queued work (macOS, 2026-12-19)

The member outcome at event 433394 was queued for 885.525 seconds while turn 83 was active. Event 434990 closed the turn. Event 434992 claimed the waiting outcome 126 ms later. This incident concerned a busy turn, with no evidence of an abandoned worker.

The host sends at most one fixed advisory to a steerable Codex session Lead after a ten-second grace period. The advisory asks the Lead to finish work that depends on its turn and yield if only waiting for members. The grace period is not a completion deadline. Only the native terminal event releases an active turn. No queue payload, result or permission is delivered by the advisory. A rejected advisory leaves the durable queue intact. Other runners retain their prior handling.

The candidate is based on 0edc8613. Its input digest is 39f813d19fdeb10819c094ec0f793cfe3164c35140f5b72341f01d672f392bd1 (SHA-256 of temporary Git index stage entries for crates, frontend including session-layout.ts, scripts, Cargo manifests, package.json and bun.lock).

- Before the fixes, `cargo test --locked -p deck2 --lib native::events::tests::queue_hint` reproduced immediate repeated idle probes and a redundant hint after the same Lead adopted a result (24.77 s). After correcting a short fixture ID, `cargo test --locked -p deck2 --lib queue_hint_preserves_current_work` reproduced an immediate startup hint (14.79 s).
- `cargo test --locked -p deck2 --lib -- native::events::tests native::process::tests steering::tests outcome_queue_ outcome_wakes_` passed 38 checks in 51.94 s. The oracles cover grace and probe cadence, exact thread and turn, absent user data, coalescing, negative and late replies, priority of explicit input, approval deferral and recovery of a previously adopted outcome after interruption.
- Independent review 1fef2d99-ffb4-4c86-a159-7fc0294e460b, attempt 2, confirmed the three corrections. Its sandbox could not write Cargo's lock file and ran zero tests. The full gate is run separately by the Lead.
- `cargo test --locked -p deck2` passed 1,066 top-level tests, 13 ignored, in 241.61 s. `bash scripts/build.sh` passed in 92.58 s with 14 Rust warnings. The build inputs were checked again before installation.
- An isolated Chromium probe derived from `scripts/live-steering-browser.cjs` held a synthetic Codex turn with two follow-ups. The old executable timed out waiting for a hint (29.15 s). The replacement passed in 16.88 s. The first queued prompt started 10,028 ms after initial dispatch, with one hint, no queue payload in the advisory, no user steering record and one dispatch per prompt in order. The member variant passed in 16.95 s, with one hint for the active turn and exactly one dispatch for each of two outcomes.
- `node scripts/live-steering-browser.cjs dist/deck2` passed in 10.88 s, including explicit Send now, native rejection, ambiguous acknowledgement, drafts, FIFO and two restart boundaries. These tests verify packaged host behavior with a simulated Codex transport. They do not establish how quickly a live model will yield.
- Installed d28df02b-3fd4-42fa-8ac6-e012f83e00c3 atomically. Signature verification and byte comparison passed. SHA-256 d9aaf14f4740088aafc834e4062e027152d2d01fb13e0a57a659043003650e64. The user controls the live host restart.
