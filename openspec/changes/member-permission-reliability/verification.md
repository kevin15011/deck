# Verification of member permissions and host maintenance

## Incident and decision

Four Antigravity implementation assignments ended without a report twice each. A generic policy refusal was recorded in each attempt. Neither the operation nor its arguments were retained. File-read counters did not prove an explicit denial. The investigation and architectural review returned reports. The defects below were independently reproduced. These records cannot establish that any single one caused all eight stops. Do not retry past tasks or grant privileges on the strength of these events.

## Permission contract

| Runner | Trusted inspection | Enforcement and limits |
| --- | --- | --- |
| Codex | Exact authenticated inspection and skill tools receive native read-only policy. | The reviewer fixture exercises the bridge with a read-only sandbox and approval policy never. A final request for input stays distinct from an empty result. |
| Claude | Read, Glob, Grep and scoped inspection, including a linked worktree. | Reviewer writes and arbitrary Bash remain denied. Apply uses its existing approval path. Empty final reports fail. |
| Antigravity | Native reads and searches plus bounded inspection. | Validate one consistent edit target and the writable role. Exact commands still go to normal review. A verified local path is distinguished from opaque arguments. Host-context Bash retains fresh approval. Denial details use categories without raw inputs. |
| Connected OpenCode | Exact Deck project and skill reads are distinguished from the read-only wildcard. | Keep native restrictions, require project trust for YOLO and reject blank member results without overwriting streamed evidence. |
| Other runners | No additional member adapter was added. | The dispatch match in session_tasks/execution.rs governs actual support. The maintenance list is not a list of member integrations. |

The shared member tool offers directory listing, numbered text and literal file search. Requests are bound to the active session, member attempt, project identity and trust. It uses ordinary project-relative paths and descriptor-relative opens. It does not interpret shell syntax. State storage, dotfiles, private key names, symlinks, multiple hard links, binary input and oversized files are excluded. A 2 MiB text input, 200 returned lines and 32 KiB of line content bound each read. Trust and member authority are checked again before returning data. No standing approval for arbitrary commands, provisioning, destructive Git, external files or port sharing was added.

## Test oracles

| Coverage | Required behavior and failure evidence |
| --- | --- |
| agy_approval member_local_edit_variants and member_shell_reviews | A trusted writer can submit a valid edit or create. A reviewer cannot. Conflicting target paths fail. A long path, including a quoted filename, must reach review unchanged. Opaque arguments fail. Valid edits and long and quoted paths failed before the changes. |
| session_mcp member_inspection_binds_project_and_revocation | A real member bridge can list and search ordinary text. Reject links, traversal, extra fields, hidden files, a custom state directory, non-members and revoked trust. The initial tool was unknown. The later custom-state regression returned success before exclusion was added. |
| Native fixtures and session_tasks blank_member_completion | The Codex quality fixture reads a known file without native approval. Claude sees the assigned worktree only. ACP exercises member edit decisions and inspection. An empty Codex completion originally returned Completed. It must fail without a report and release the reservation. Existing scheduler coverage checks recovery with queued input and uncertain ownership. |
| connected_opencode runtime trusted_inspection_survives | An authenticated trusted member has an inspection exception without granting Bash or preview. An untrusted project or native deny/ask policy must not acquire it. The reviewer policy initially returned no exception. |
| settings-search browser tests | The actual target folder receives an explicit grant before creation. Decline, rejection and lost replies preserve the draft without silently replaying authority. The consent option originally stayed checked after an interrupted reply. The CLI and runner controls originally could not be found. Tests check a standalone install, identity-bound update and manual Pi handoff. |
| external_tools isolated npm and installer fixtures | An external CLI survives. A stale package or wrong destination fails. A requested release must be used and verified. The original command hid checksum failure. Tagged version and pinned npm fixtures failed before correction. Raw diagnostics stay private and profiles stay unchanged. |
| terminal tests | A valid legacy opt-out originally disabled access. Existing files remain unchanged. A forced legacy request cannot close idle or busy shells. Transport authorization, revocation, shutdown and corrupt-state behavior still apply. |

## Independent review and corrections

Quality examined the working sources twice on Codex. The first review identified a non-hidden state directory, missing OpenCode exceptions, fragmented quoted paths, uncertain consent replay and Context Mode update version drift. The second review confirmed the state, consent and package fixes in source. It identified two remaining cases. A native file denial could be overwritten by a later Deck rule. A quoted filename followed by a command separator was still rejected. Both regressed under targeted tests before correction. The host now builds the OpenCode session policy from the attested native inventory, keeps explicit restrictions and applies the same policy on resume. The Antigravity reviewer receives the unchanged command including its separator. The Lead checked the corrections with the tests below. The reviewers did not run code or attest a final tree.

The first host gate also exposed a handoff length regression, a prior expectation of a blank successful report after a real approved effect, and one login handoff deadline. Guidance now counts against the existing 32 KiB budget. The continuity test checks the effect, native resume and subsequent consent reuse while requiring a failed outcome for an absent report. The login test passed independently but hit its 100-poll startup window a second time under parallel load. Its cancellation now waits for a real handoff or early completion with a five-second failure bound. The 150 ms simulated login deadline, production deadlines, cancellation, account reread and secret checks are unchanged.

## Verification inputs and commands

The base is 7bd7bc63b8a911bd581773f7e67e5611d94751e4. Candidate trees include the pre-existing workspace changes. The real index was not modified. The gate environment used macOS, the shared Cargo target, the project Rust toolchain, Python 3.11, OpenSSL 3, Bash, a short canonical TMPDIR, six Rust test threads and the locally cached Bun 1.4.0 pinned in CI. Commands were run through repowise distill. Durations below are elapsed time. See [maintenance observations](../session-trust-and-maintenance/verification.md) for the installer evidence.

| Command | Source and scope | Result | Tree and inputs |
| --- | --- | --- | --- |
| python3 -m unittest discover -s scripts -p 'test_*.py' | CI, scripts | 19 passed in 5.36 s | scripts unchanged throughout |
| bun test frontend/src | CI, browser and unit suite | 246 passed in 25.84 s | 2c0ef2fbb2776cf881b954eb6bfe93afee5bb6f5, frontend and build dependencies |
| bun run build | CI, browser assets and SDK bridge | passed in 0.47 s | 2c0ef2fb, production inputs unchanged |
| bun test frontend/src/settings-search.test.tsx | Protected rerun, actual consent and maintenance requests | 14 passed in 9.80 s | 7ee13950e8f40355843e5c5cd15d2dfc13e85089, only change to earlier tree was extra successful grant/retry coverage |
| bun run typecheck | CI, types including the extended fixture | passed in 6.53 s | 7ee13950, frontend sources |
| cargo test --locked -p deck2 --lib -- connected_opencode::runtime:: member_shell_reviews qualified_continuity_uses bounded_handoff_preserves login_completion_cancellation --test-threads=1 | Affected failures and review corrections | 7 passed in 31.41 s | Before final default policy normalization, superseded by final gate |
| node scripts/dictation-compat.cjs target/debug/deck | CI, isolated stores | passed in 5.83 s | c2ad9dd7, debug host e2c36a41 |
| node scripts/dictation-browser.cjs target/debug/deck | CI, isolated browser and synthetic audio | passed in 30.96 s | c2ad9dd7, same debug host |
| cargo test --locked -p deck2 --lib -- [filters below] | Protected independent rerun covering the review findings, new-session authority, settlement, queue recovery, terminal authorization, installers and fixture cancellation | 21 passed in 29.98 s | c2ad9dd77b035361d22aa9c5425f3c08c15b0648, only change since 44fdf581 was runner_management_test.rs |
| cargo test --locked -p deck2 | CI, complete macOS host gate | 1,010 passed, 13 ignored, 0 failed in 203.65 s, exit 0 | c2ad9dd77b035361d22aa9c5425f3c08c15b0648, unchanged before and after the run. Nested filtered subprocesses are not counted twice. |
| git diff --check | Project hygiene | passed | c2ad9dd7, tracked changes |

Protected rerun command

```sh
cargo test --locked -p deck2 --lib -- login_completion_cancellation effective_inspection_respects trusted_inspection_survives member_inspection_binds member_shell_reviews member_local_edit agy_member_ external_tools_cbm_installer external_tools_playwright_install readonly_quality_consumes qualified_continuity_uses bounded_handoff_preserves blank_member_completion stopped_codex_member_releases settled_member_failure_releases quality_regression_project_retrust legacy_force_disable config_and_transport_are_guarded
```

### Scope and limits

- The earlier local Bun 1.3.11 suite had inconsistent browser timeouts. The repository-pinned Bun 1.4.0 ran the suite cleanly. The subsequent test-only trust expansion passed in the affected browser file.
- The release binary, daemon, runner installations, workspace trust, user profiles and live provider configurations were not changed. The new build was checked through fixtures with a debug host, without invoking real provider accounts or upgrades. The project OpenSpec CLI was unavailable. Files were checked structurally.
- The two intermediate host runs identified the handoff, blank-report expectation and cancellation timing issues described above. No assertions on effects, cancellation, bounded history, role restrictions or user decisions were dropped.
- An eligible paired device can open a web terminal after an upgrade even when an older host preference had it disabled. No ports are published automatically. Arbitrary Bash remains outside the authority of read-only roles. Actual upstream provider availability, platform sandboxes, external installation ownership and live account permissions can still affect operations.

## Member access follow-up, 2026-12-19

A live Apply attempt completed a read and stopped at an execute request. Its original category did not identify the exact command or rejection reason. The following regressions establish reproducible causes independently of that missing evidence.

- Before the fix the ACP shell fixture produced no review and the project bridge returned an error on a dot-relative path. The oracle requires an exact command, a project-bound directory and a fresh decision for an eligible host shell. It rejects conflicting copies, unsafe paths and sensitive arguments. The inspection fixture requires ordinary absolute and dot-relative project paths to work while denying traversal, symlinks, private state and revoked trust.
- The first Git inventory run failed for the trusted bridge, Codex read-only filter and Quality assignment. The oracle requires the same confined Git reader on all trusted member adapters, absent for Lead and untrusted members. Native restrictions still apply. Inspection never grants generic Bash.
- During iteration, 16 focused permission tests passed in 47.15 s and 21 broader protected cases passed in 51.14 s, including compilation. The final gate covers these changes together with the adapter work.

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

## Trusted shell execution and review, 2026-12-19

Both original Antigravity Apply attempts ended without a report after one execute refusal. The old label could also mean unsupported input. Neither failure retained the command. The successful follow-ups used direct file edits. No live shell success can be inferred.

- Failing first. `cargo test --locked -p deck2 --lib -- member_shell_distinguishes quota_distinguishes` reproduced a false conflict on identical inputs with a boolean Blocking flag, plus false exhaustion on positive balances. Both failed in 24.25 s. The combined targeted gate passed 24 cases in 30.29 s after normalization.
- A second red run exposed the previous role veto on Antigravity, Claude and OpenCode. Four of six tests failed in 41.48 s. The new oracles require a reviewed command or effective ask instead of a categorical rejection. Native file edit limits and explicit runner denies still apply.
- The macOS ACP fixture uses a temporary project, rejects the first command, verifies the next command on the review, and executes a fixed Bash marker only after allow-once. A separate untrusted case receives no such grant. The provider is simulated. A scoped run of `cargo test --locked -p deck2 --lib -- agy_member_ agy_permission_ agy_approval:: member_permissions::` passed 18 in 31.74 s after updating the phase-two approvals.
- Review found a missing cwd credential check, untrusted test setup, empty account observations and stale quota errors. These were checked against source and addressed. The later role change is under separate review.

## Follow-up on native review scope

Quality attempt 2 identified reusable OpenCode consent on read-only shell requests. The native decision test failed on an unexpected identity (25.67 s). The same role and permission predicate now gates automatic handling, session identity and the persistent approval note. The test supplies native always patterns for both Bash and external directory requests and checks that investigation and review receive neither grant, with Apply as a positive control. Explicit native denials still take precedence. The separate quota cache finding and browser checks are tracked in the remaining-subscription-quota brief.

### Final verification

Working tree on 7971c2b51bd33efb6f315f314584dab9b6f18e1e. Shadow index SHA-256 d1f28684a127f3524a2c5819fa6366a1230d578ab8bd28438fa99026bea20a0d covers crates, frontend, scripts, Cargo manifests, package.json and bun.lock, including untracked implementation files. The user index was not updated.

- `cargo test --locked -p deck2` with six threads passed 1,049 tests in 243.21 s, with 13 ignored. Nested subprocess reports are counted only once. An earlier focused run saw a timeout on ambiguous Antigravity resume. Both the full gate and the independent run below passed it.
- `cargo test --locked -p deck2 --lib -- member_shell_ agy_member_host_context agy_member_rejects_empty_reports agy_member_uses_host_context agy_member_ambiguous_resume member_permissions:: quota_failures_settle quota_distinguishes agy_permission_replay protected_git member_cancel_during retained_transport_preserves_live_revocation claude_sdk_bash_approvals bash_cannot_bypass --test-threads=3` passed 17 in 11.40 s. The checks include fresh one-time approval after denial, untrusted restrictions, replay refusal, cancellation without sibling loss, protected Git, explicit provider restrictions, shell metadata, missing reports and retention of the last known quota on failures.
- Local fixtures exercised real Bash with a simulated ACP provider. The installed host predates these changes. Successful live file edits from the follow-ups do not prove that the new adapter has run a live Antigravity command. No installation or publication was performed for this follow-up.

## Antigravity foreground Bash after restart

The active Deck process and installed fe7fe3ca executable matched. Investigation attempt 1 reported one unsupported shell format, two failed provider reads of unknown permission status, and no report. Attempt 2 was a schema-only follow-up. It reported a required toolSummary string, command and scheduling delay and optional daemon, sandbox and notification controls. These field names are present in the installed 1.6.1 CLI. The original ACP payload was not retained. This establishes a reproducible incompatibility, not an exact reconstruction of that attempt.

On the working tree based on 7971c2b5, build inputs SHA-256 36bc4bc60bb6d3592b865927abbb770d75c27a3ff8aefd86da494ac4766352d8:

- Red: the reported request failed with ShellInput and a provider fixture saw a refusal before the command could reach review (33.00 s). The dedicated Investigate path also received fixture-no instead of one-time approval before the fix (31.91 s).
- Green: `cargo test --locked -p deck2 --lib -- agy_member_ agy_approval:: agy_permission_ protected_git` passed 19 in 30.61 s. Typed summaries and scheduling values do not alter command bytes. False or null scope flags remain ordinary foreground execution. A request to disable sandboxing or run a daemon is not silently treated as a foreground command. Conflicting copies remain rejected. The original Apply test still verifies the marker write.
- Independent rerun: `cargo test --locked -p deck2 --lib -- member_shell_ agy_member_investigate_runs agy_member_host_context agy_member_uses_host_context agy_permission_replay protected_git member_cancel_during --test-threads=2` passed 10 in 4.96 s. The macOS investigation fixture first observes a refusal and then sends a separate request. It verifies the exact reviewed command before running /bin/bash in a disposable project and asserts the actual directory and two lines in frontend/src/quota.tsx. No production account, installed host replacement or live provider execution was part of these checks.
- The active installed build predates this fix. The later review and gate below supersede these intermediate checks.

### Native path and relay follow-up

Quality attempt 1 confirmed the reported command shape reaches review. Its source review on blobs 6ea62b68, 10e7956c, dbe42fcb and 6443d2be identified two additional failure paths and missing test comments. The following direct verification covers the subsequent changes.

- Red: `cargo test --locked -p deck2 --lib -- member_shell_reviews_project_paths agy_member_investigate_runs_project_bash` failed both tests (32.64 s). The path followed by a shell separator yielded ShellSensitive and an ACP tool ID of 200 bytes led to a refusal in the macOS fixture. Neither is proven to be the cause of the original live failure.
- Green: both passed in 23.78 s. The path scan preserves the exact reviewed command and still rejects opaque data after operators. The native Bash relay honors the original ID without truncation. Tests verify the 200/201 native and 128/129 generic boundaries. The fixture sets the subprocess directory explicitly. This does not establish native provider directory selection.
- Final build-input SHA-256 f4d0e64685d9f1b1f534520540e31f31bf4c5e35a948ee9b069dcb2521f926e4 on 7971c2b5. `cargo test --locked -p deck2` passed 1,052 tests in 233.77 s, 13 ignored. `cargo test --locked -p deck2 --lib -- member_shell_ agy_member_investigate_runs agy_member_host_context agy_member_uses_host_context agy_permission_replay protected_git member_cancel_during native_bash_tool_id_limit bash_cannot_bypass relay_response_is_bound --test-threads=2` independently passed 13 in 5.50 s. The installed Deck and live Antigravity have not been exercised with this new candidate.

## Trusted session YOLO on macOS

The installed host admitted Investigation, Apply Fast and Apply Deep under YOLO. All three real Antigravity members completed on their first attempt, including a Bash working-directory and line-count probe. The user reported the extra prompt on that installation. The candidate below was tested locally and has not replaced the running daemon.

- Before the change, `cargo test --locked -p deck2 --lib -- agy_member_investigate_ agy_member_host_context_ agy_member_uses_host_context` failed the two YOLO cases with 3 passes in 35.34 s. The adapter had required review on macOS and for investigation even with session consent. The fixture checks actual shell output and marker creation without a manual response, separate Ask first decisions and untrusted isolation. A simulated destructive Git request must still reach review and is never executed. The expanded focused run passed 11 cases in 31.93 s.
- Quality task 5337c359-7eda-404f-bc7d-c30ad885d3dd, attempt 1, event 428033 identified native OpenCode wildcard allows and reusable protected decisions for Apply. Both regressions reproduced with `cargo test --locked -p deck2 --lib -- yolo_member_shell member_shell_read_only_reviews` (2 failures, 26.15 s). Native Bash must route to the host for all member roles, explicit denies must win, ordinary commands with metadata must proceed, and protected or missing commands must not receive a reusable decision.
- Base 7971c2b5. `cargo test --locked -p deck2` on build inputs f1df5bd8 passed 966 library tests, including both OpenCode cases, with 11 ignored in 159.85 s. Two restart cases timed out waiting for the old manual YOLO approval. The only subsequent source change was in agy_test.rs. Both cases now assert no pending member prompt while the provider checks the response and the test checks completion and resume dispatch counts. `cargo test --locked -p deck2 --lib -- agy_acp_normal_entrypoint_and_restart agy_member_ambiguous_resume_stops_before_dispatch` passed both in 29.84 s.
- Final build inputs SHA-256 9e4d34a9b9584136f0ef5b3320b562e800d3b672a8e1907189f8205fb4f6d255, computed from Git stage entries for crates, frontend, scripts, Cargo.lock, Cargo.toml, package.json and bun.lock using an isolated index. `cargo test --locked -p deck2 --bins --test '*'` passed the remaining 87 tests with 2 ignored in 90.46 s. `cargo test --locked -p deck2 --doc` found zero tests in 2.73 s. Aggregate coverage across runs was 1,055 passed and 13 ignored. The independent rerun `cargo test --locked -p deck2 --lib -- agy_member_investigate_ agy_member_host_context_ agy_member_uses_host_context agy_permission_replay protected_git explicit_yolo claude_apply_uses_yolo connected_opencode::runtime::member_permissions member_shell_read_only_reviews --test-threads=3` passed 14 in 4.97 s. No fresh live session against the candidate, live provider matrix or Linux run is claimed.

## Private shell authorization in YOLO

- A live macOS Antigravity investigation had a single ShellSensitive refusal before YOLO and an empty end_turn. The recorded category does not identify the exact command. No automatic retry was attempted.
- On d26a55cd, `cargo test --locked -p deck2 --lib agy_member_investigate_yolo_skips_shell_prompt` failed in 15.46 s. A request to grep the Rust identifier automatic_predecessor_issue received fixture-no. The strengthened fixture runs a fixed Bash search in the temporary project and verifies the exact match and absence of approval decisions. Ask first must continue withholding sensitive input. Protected Git, conflicting copies, sandbox overrides and the internal bearer must never be silently authorized.
- `cargo test --locked -p deck2 --lib -- agy_approval:: agy_member_investigate_ agy_member_uses_host_context agy_member_host_context_ yolo_shell protected_git` passed 16 in 47.82 s. Quality independently reviewed the four source and test files and requested a protection comment, now included.
- `cargo test --locked -p deck2` passed 1,056 with 13 ignored in 241.63 s. Build input hash at launch was 9c3566ee73547a9f2b55fa1ccdbd53cceec945a84c5f185529d7dda172e4bb76. Only the test comment changed after launch. On final inputs af656e15278d596ac0bddaa977ad7cddf80373238d3a99b61b838a184fa91078, `cargo test --locked -p deck2 --lib -- yolo_shell_keeps_arguments agy_member_investigate_ agy_member_uses_host_context agy_member_host_context_ agy_permission_replay protected_git --test-threads=2` passed all 8 in 17.73 s. No live daemon replacement or live provider replay was performed.

## Explicit ACP execution options (macOS, 2026-12-19)

- Apply Fast reported a shell scope refusal and an empty provider response. The report does not reveal the original command or distinguish the two flags. No failed user command was replayed.
- Red on base 0edc8613 with the new ACP fixture. `cargo test --locked -p deck2 --lib agy_member_investigate_yolo_skips_shell_prompt` selected fixture-no for IsDaemon in 15.26 s. The fake provider requests pwd with each flag independently and expects one-time approval for an authorized live trusted member. It never starts a daemon or changes a real sandbox.
- `cargo test --locked -p deck2 --lib -- agy_member_ agy::approval:: bash_action_view_displays protected_git claude_bash_review` passed 11 cases in 19.22 s. The independent rerun `cargo test --locked -p deck2 --lib -- agy_member_investigate_yolo agy_member_host_context_ member_shell_ yolo_shell_keeps bash_action_view_displays protected_git --test-threads=2` passed 12 cases in 2.78 s. The checks reject mismatched envelopes, missing authority and reusable or silent review for flagged requests in Ask first. They retain the protected Git path.
- Review d8596c03-3426-4806-9213-47c5b461f00f, attempt 1, found no consent blocker. The review also identified a destination visibility regression in mobile notifications. In `bun test frontend/src/app-navigation.test.tsx`, the notification acknowledged a hidden chat (4.47 s). Both mobile and history checks passed after revealing the destination before acknowledging (2.91 s).
- `cargo test --locked -p deck2` passed 1,061 top-level tests with 13 ignored in 226.98 s, excluding two nested subprocess summaries. Input digest 0c9a5e9f7899944482a8c48729e3b9d0e96d880d760f9d2295c16fcc370c5d04. Only frontend changes followed. Final build input digest 9b3c8ea977335778bf2dff73201f3037bfd314b3a528a95b671b71acff296085 (Git stage entries for crates, frontend including session-layout.ts, scripts, Cargo manifests, package.json and bun.lock). `bun test frontend/src` passed 293 tests in 34.54 s. `python3 -m unittest discover -s scripts -p 'test_*.py'` passed 19 in 5.03 s.
- `bash scripts/build.sh` passed with TypeScript and 14 Rust warnings in 95.66 s. Installed build 9a461c11-0509-4b7f-bed0-4dd0f809fff0 matched dist/deck2 by byte comparison, code signature verification and SHA-256 27ebf11eff5f32c83a91f2bebb5c25703872d7a42727855078b8b1a928c9f8c9. No live session was restarted. No real provider execution is claimed for the flagged commands.
- The release check used disposable macOS hosts. The old binary retained 0, 1, 2 exited children over two restarts (3.54 s). `cargo test --locked -p deck2 --test self_update restart_reaps_previous_lifeline` passed in 19.44 s. Isolated Node probes observed 0, 0, 0 on the new binary (2.86 s), and 0, 1, 0, 0 across an old restart and replacement followed by two new starts (5.12 s). Startup waits at most 100 ms for a late keeper, so a later exit can still require another restart. WebKit probes passed for desktop layout isolation and reload (3.83 s) and mobile view restoration (2.54 s).
