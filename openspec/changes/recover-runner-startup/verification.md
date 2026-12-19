# Startup recovery evidence

## Claude

Base `7bd7bc63`. Scoped diff `2d4c3de56d4d` includes the two new TypeScript files. The built and embedded Node bundles both hashed to `57e47fd2847f` (SHA-256 prefix).

- `bun test crates/host/bridge/claude-usage.test.ts` went from six failures to 13 passes in 19.19 s. Covers missing evidence, recovery on later reads, explicit denials, cancellation, timeout and transport failure.
- `cargo test --offline --locked -p deck2 --lib claude::tests::claude_sdk_startup` reproduced a blocked cold send with the previous bundle in 14.64 s. Both startup tests passed with the new bundle in 29.58 s.
- Independent exact rerun of `claude::tests::claude_sdk_startup_usage_rechecks_before_cold_and_warm_dispatch` passed in 7.28 s. The fake CLI recorded two reads per recovered command, one initialization and one send per command. Persistent missing credit status produced three reads per attempt, no host retry and no further sends.

No live account, chargeable model call or installed daemon was used.

### Claude after independent review

Scoped diff `1124eee5b95e` and matching built and embedded bridge `0d8304ce8c92`. With only 100 ms remaining, the old decision made three reads. The new decision returns the missing-credit reason after one read when the next wait cannot fit. The owner reported 15 Bun passes in 19.09 s, a focused TypeScript check in 1.00 s, and three Rust startup and member passes in 37.66 s. A Codex-led member fixture observed two Claude reads and one send for transient uncertainty, three reads and no sends for persistent uncertainty. The warm failure path clears retry state by inspection. A pre-existing retry was not seeded in that test.

An independent Bun rerun passed six cases in 0.67 s, covering near-deadline evidence, cancellation during a read, fresh confirmation, plan mismatch, enabled credits and exhaustion.

## Codex

The first scoped diff `9fada39daf66` reproduced blocked delivery with a persistent pending optional server. The owner reported one initial failure in 57.45 s, 14 focused passes in 34.25 s and a repeat recovery pass in 15.81 s. Review found that the one-second optional deadline could reject a required or unclassified server still starting.

The corrected diff `6e269d830bf3` gives mandatory registrations precedence and limits the one-second grace period to verified optional registrations on the initial launch. Late required and plugin connections and a registration collision failed before correction (three failures in 21.77 s). Six focused tests passed in 39.01 s after correction. A timing rerun passed in 10.43 s.

Independent rerun on the combined working tree passed all seven selected tests in 18.59 s. The fixtures check one send, no leaked tools, continued sibling operation, restored normal capabilities, cancellation and queue continuity across a disconnect and restart. The 90-second deadline was not exercised to expiration.

```sh
cargo test --offline --locked -p deck2 --lib -- mcp_startup_ unknown_codex_turn_preserves_partial_output_and_dispatches_queued_input_once preparation_cancel_settles_target_and_keeps_sibling_warm session_restart_settles_after_disconnect_without_replay --test-threads=3
```

An isolated local Codex 0.177.4 app-server probe used a disposable config file, an ephemeral thread and no model turn. Disabling a direct server in the thread returned `disabled`, an empty tools object and no tool error. A CLI-only synthetic registration lacked a usable transport under the partial override. This probe establishes the file-backed inventory shape only.

## Independent review

Review covered both scoped diffs above, including the late-start fixes. Follow-up work covers the Claude backoff budget and reason, Codex final-page handling, one-shot isolation, unretained Leads, cancellation and targeted fixtures.

The local Codex 0.177.4 experimental JSON schema requires `data` on the list response and `tools` on each server. It permits an omitted `nextCursor`. A second offline probe confirmed the disabled direct server row and effective false values for apps, connectors, plugin hooks and plugins. Keep explicit direct-server exclusion evidence and require affirmative launch policy before treating a plugin as optional.

### Codex after independent review

Scoped diff `951727a9ff79`. The owner reproduced five failures across two fixture runs (24.27 s and 21.43 s). The failures covered a valid terminal page, an unverified unretained launch, isolation and a cancelled retry that acquired an extra process. The focused native suite passed 13 cases in 46.98 s. Two plugin and cancellation checks passed again in 5.94 s.

- A final page may omit the cursor. A malformed or repeated cursor or missing tools object still prevents sending.
- Only an unambiguous Context Mode plugin may disappear after explicit isolation. The disposable local app-server probe confirmed effective plugin disablement and an absent Context Mode row. Direct exclusions still returned disabled rows with empty tools. The probe had no provider account or running third-party plugin.
- A full pool must keep the idle sibling on its original process. A cancelled retry followed by queued input must yield two initializations and exactly one turn start, for the queued input. The wire fixtures assert these counts.

## Combined candidate

On base `7bd7bc63`, Claude `1124eee5b95e` and Codex `951727a9ff79` matched before and after the run. The Lead reviewed the follow-up changes against the independent findings. The final scoped diff passed `git diff --check`.

- `cargo test --offline --locked -p deck2` passed in 4 min 22.09 s. The runner reported 1,006 passes, 13 ignored and 1,858 filtered across 17 suites.
- The Lead reran the four filters below in 16.50 s. All passed. This exercises the revised cancellation and plugin boundaries, absence of retained capacity and Claude member dispatch counts.

```sh
cargo test --offline --locked -p deck2 --lib -- mcp_startup_cancel_before_retry mcp_startup_plugin_only mcp_startup_unretained claude_sdk_member_assignments_and_outcomes --test-threads=3
```

No installation or live account test. The one-second grace period applies after an inventory response establishes that only provably optional servers are pending. It cannot shorten an RPC that has yet to return a status. Unverified billing evidence or ambiguous tool ownership can still prevent a send.

## Connected dispatch without MCP discovery, 2026-12-19

This contract supersedes the earlier startup grace period for connected sessions. A runner may register a managed transport. The host no longer waits for MCP inventory to send a message. A tool-specific approval can still require source evidence. Legacy disconnected execution must still establish isolation.

- The initial Codex regression failed before dispatch with `Optional MCP runtime could not be verified before dispatch`. The fixture injects an unavailable catalog on an otherwise connected server. The oracle requires three completed sends, one per user input across cold start, resume and reuse, with zero status requests on the protocol trace.
- The initial Claude and OpenCode regressions failed on repeat SDK startup and a recorded `GET /mcp`. The fixtures require dispatch without tool discovery. Duplicate managed registrations, account readiness and restricted native permissions retain their separate checks.
- The six targeted adapter cases passed in 59.03 s including compilation. The command was `cargo test --locked -p deck2 --lib -- claude_sdk_skips_mcp_discovery ordinary_catalog_execution_and_restart_with_codex_absent claude_sdk_startup_retries_and_recovers claude_sdk_batches_rapid_deltas claude_sdk_lead_coordinates_with_codex claude_sdk_startup_usage_rechecks`. The SDK fixture now injects registration failures at registration, so removing discovery cannot silently remove retry coverage.
- `bun run typecheck` passed in 4.82 s. `bun test frontend/src` passed 264 tests in 34.52 s before the final bridge-only adjustments. The debug startup fixture reported zero MCP pages and one version probe in 9.23 s.

### Combined verification on macOS arm64

Base `7971c2b51bd33efb6f315f314584dab9b6f18e1e`. An isolated temporary index covering `crates`, `frontend`, `scripts`, Cargo and Bun manifests and locks produced tree `c2228bba8053bfe5b988f32a776a1de8c1eaf91b`. SHA-256 of the staged file list for these inputs was `1df7de2ed08e5a48012e4798f196df33c25136c47eed781a016c7989aa724e4e` before and after the tests. This includes existing local work. The working index was not changed.

- The earlier four-thread run took 380.93 s. The combined gate `RUST_TEST_THREADS=6 cargo test --locked -p deck2` passed 1,046 with 13 ignored in 235.34 s using the macOS CI concurrency. Counts exclude nested filtered fixtures.
- `bun test crates/host/bridge/claude-usage.test.ts` passed all 15 tests in 20.50 s. Both changed Node fixtures passed syntax validation. `git diff --check` passed.
- A separate Lead rerun passed 11 tests in 4.63 s. It protects cancellation and queued delivery after restart, cold and retained startup, role limits, native permissions, project identity and the fresh macOS shell decision. No further delegation or live account exercise was used. The rerun is separate from the full suite and is not independent review of the final patch by another person or agent.

```sh
cargo test --locked -p deck2 --lib -- member_shell_reviews member_inspection_binds readonly_member_keeps agy_member_host_context session_scope_and_busy_queue intrinsic_coordination unverified_optional_mcp trusted_inspection_survives stopped_codex_member_releases_queued_lead_input_after_restart readonly_quality_consumes_scoped_skill --test-threads=3
```

### Local release

- `./scripts/build.sh` completed in 101.08 s with 14 unused import and dead code warnings. The input fingerprint matched after compilation. The signed local arm64 binary passed `codesign --verify`, `build-info` and version checks. No public release was made.
- `node scripts/codex-startup-fixture.cjs dist/deck2 <timing-file>` passed in 4.24 s. Six turns used one thread, one version probe and zero MCP status pages. Synthetic resumed medians were 4 ms preparation and 11 ms first output. These timings do not measure a live provider.
- A macOS adaptation of `scripts/application-restart.cjs` passed in 18.70 s using a disposable host, the previous binary, the new release and an inode check through lsof. It checks busy confirmation, stale generation rejection, cancellation, activation and browser authentication.
- `node scripts/lead-stream-browser.cjs dist/deck2` passed cold and warm zero-probe checks but failed the send animation check in 16.09 s. The fixture now declares its final answer phase so progress text is not treated as an answer. Diagnostic runs on the prior and new binaries measured the same 13.328125 px offset against the 12 px limit. The prior comparison used the prior startup expectations. The motion failure remains open and assertions after it did not run.
- Local replacement was atomic. `dist/deck2` and the installed executable matched byte for byte. Deck 2.4.0 build `c4ca2e75-b45e-4842-a395-9d6d82dea24c` has SHA-256 `9b1ebdd417b7a6bad417b5cc7f3223d6cdf003f17baeac11d0f39843ad58579f`. The live process still mapped the prior executable with one running and two queued inputs. No forced restart.
