# Context Mode verification

## Codex registration ownership

The follow-up to `82cf4b56` tests Git tree `eeec784765311d0ea6dc5bd2b5bf7e31715ab913` before the OpenSpec edits. A recognizable legacy registration can belong to the user. Startup and Refresh must preserve both files until the user chooses Repair. Later automatic updates require an intact fingerprint of the repaired entry. Plugin removal still requires separate ownership evidence.

The isolated daemon check failed before the fix with `Unapproved registration rewrite` using a copy of Context Mode 2.2.17. The check compares file bytes and inodes across startup and two refreshes. The settings test also caught a repair request sent without confirmation. Cancelling must send zero requests.

- The Rust Context Mode tests passed 39 cases with one marketplace case ignored. A separate run of ten focused cases passed in 0.82 s, including interrupted repair, same-version edits, hook ordering and plugin ownership.
- The full Cargo command below passed 902 tests with 14 ignored, excluding two nested test invocations. The run took 10 min 15 s including dependency recompilation, exceeding the five-minute incremental target.
- `bun test frontend/src --timeout 30000` passed 213 tests in 63 s. The five focused settings tests, `bun run typecheck` and `bun run build` passed.
- `python3 -m unittest discover -s scripts -p 'test_*.py'` passed 19 tests in 11 s.
- `python3 scripts/context-mode-continuity.py --binary target/debug/deck` passed in 39 s. Codex listed one enabled server with a private copy of Context Mode 2.2.18. Hook order and approval policy survived repair. Unapproved hooks remained untrusted. Codex warned that it could not create PATH aliases under the temporary home.
- The same script simulated 2.2.1 → 2.2.13 with one Repair, then 99.1.0 after restart without user input. In a separate protocol fixture the Lead and three members completed during drift and the queued message ran once. These checks do not establish live provider execution or hook approval.

## Original verification before the ownership fix

The following results describe the earlier candidate. The ownership checks above supersede its behavior for automatic migration of legacy Codex registrations.

This is a source verification on Linux, based on `9381c467` plus the existing execution continuity work. The digests identify the tested workspace even with unrelated, uncommitted changes. The candidate includes the two opt-in scripts. It does not include OpenSpec notes in the digest.

| Input | SHA-256 |
| --- | --- |
| Sorted path and content checksum list | `7b540cfc42d24a86bea4745e453976803cc1f11c62b0305008bd2b4e2a10fe8a` |
| Debug daemon used for isolated verification | `2409350577fb7f778256160b56b296c76ddcdbcc1d581c4f7ac67d356f32b392` |

```bash
git ls-files --cached --others --exclude-standard -z -- Cargo.lock crates frontend scripts/context-mode-continuity.py scripts/context-mode-bundle.py scripts/execution-continuity.py | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum
source scripts/env.sh
repowise distill cargo test --locked -p deck2 --no-fail-fast -- --test-threads=4
python3 scripts/context-mode-continuity.py --binary target/debug/deck
python3 scripts/execution-continuity.py target/debug/deck
```

Use the single Cargo directory per AGENTS.md. The daemon scripts start temporary hosts and require assertions. The Context Mode test needs Codex on PATH and one local plugin release in the source profile. It copies the plugin and local marketplace metadata into new homes. The runner credentials, trust records and chat history stay in the original home. The continuity test uses a fixture transport. Frontend commands come from the Bun project and its test layout.

## Coverage by runner

Each cell describes the strongest relevant observation. **Shared** means the host policy was exercised in isolation. **Fixture** means deterministic native responses, files or package contents. Neither proves a live provider turn. An open cell still requires native validation.

| Scenario | Codex | Claude Code | OpenCode | Antigravity |
| --- | --- | --- | --- | --- |
| Clean installation and Deck update | Vendor fixtures, external marketplace test ignored | CLI fixture with asserted arguments and postconditions | Private package generation switch | Staged package fixture |
| Pre-existing external install or custom settings | Real copied cache and customized fixture | Real copied registry and competing declaration fixture | Global and project fixtures | External MCP and link fixtures |
| External or automatic update and deleted prior release | Running daemon, simulated manifests, retired cache | Registry and project generation fixtures | Pointer and project generation fixtures | Pointer and package integrity checks |
| Partial update or failure | Journal recovery and competing writer fixtures | No-effect CLI, SDK failure before dispatch | Modified package and linked pointer rejection | Failed upgrade preserves prior package |
| Repeated Refresh and Repair | Byte equality and a conflict with later user hooks | Settings Refresh, recovery via native channel | Shared, private store checks | Shared, private store checks |
| Disable and enable | Live isolated host across restart | Settings fixture | Shared and native disable fixture | Shared and role restrictions |
| Removal and reinstall | External and modified ownership refusal | CLI uninstall, marketplace retained | Sealed payload removal and intervening edits | Uninstall, data preservation and resumed retirement |
| Stale paths, duplicates and hooks | Real native MCP listing, trust-sensitive migration and direct bundle checks | Conflicting registration fixture and direct bundle checks | Overlap rejection, plugin events open | External alias checks, no ACP hooks |
| Concurrent changes and restart | Two host locks, changed targets and partial publication | Lifecycle gate and irrelevant preference changes | Selection replacement and ownership across activation | Interrupted cleanup and shared ownership recovery |
| Lead, members and queued input during changes | Temporary daemon with protocol barriers | SDK degradation and reuse fixture, multi-member case open | Role projection fixture, live case open | Constrained ACP fixture, live case open |
| Local use without fetching a package | Cached Codex and direct server | Cached plugin and direct server | Sealed local package fixture | Sealed local package fixture |

A complete uninstall followed by a fresh marketplace reinstall, real background marketplace upgrades, network isolation at the OS level and multi-hour live-provider sessions remain untested. No live configuration was changed. The compatibility matrix describes the runner-specific restrictions and the boundaries for RTK, Codebase Memory and Playwright.

## Native checks

Run only against trusted bundles. These commands execute local vendor code with a disposable home and synthetic hook payloads. They do not install hooks or grant trust.

```bash
python3 scripts/context-mode-bundle.py codex "$HOME"/.codex/plugins/cache/context-mode/context-mode/2.2.14
python3 scripts/context-mode-bundle.py claude-code "$HOME"/.claude/plugins/cache/context-mode/context-mode/{2.2.4,2.2.7}
```

The three bundles passed in 9.952 s. Each completed MCP initialization, listed nine unique tools and returned a successful nonempty `ctx_stats` result. They reported `dev` as their server version. Each manifest had one handler per tested event. Direct invocation succeeded for SessionStart, UserPromptSubmit, PreToolUse and PostToolUse. Only SessionStart produced output. These checks cannot demonstrate automatic single delivery in an approved native session.

Codex 0.177.3 listed exactly one enabled server after repair. The disposable profile lacked approval for plugin hooks, so Deck reported incomplete. Claude Code 2.1.346 selected the enabled 2.2.7 user installation from a copied registry. The available OpenCode CLI was 2.4.4 and Deck's connected route requires 1.19.1. The Antigravity 1.5.29 CLI help did not establish ACP launch support. Neither received an end-to-end native turn. No macOS validation was performed.

## Independent review and regression evidence

The independent reviewer inspected the candidate, ran 44 focused tests with one ignored and checked actual Codex trust and MCP precedence in temporary homes. Two new tests failed before the fixes. Claude bookkeeping and unrelated project edits now leave the selected generation unchanged, while a relevant MCP edit changes it. Removing a non-final Codex hook group would change approval positions. The repair now returns a conflict and preserves both original files in that case. The focused rerun passed 50 tests with one ignored. The reviewer did not certify the later fixes.

The first full Rust gate found three failures in Codex preparation and reuse. The untrusted case had incorrectly skipped hook inventory. Inventory now detects drift independently of the launch restriction. All six targeted checks passed in 33.973 s including compilation. The regression guard requires a single dispatch on settled inputs and keeps untrusted plugin execution disabled.

The member proposal regression exercises more than sixteen sequential proposals while retaining rejection of uncorrelated events. The probe cleanup test exercises malformed replies with surviving children. Neither fix attributes a historical incident to an event that was never captured. See [incident evidence](diagnosis.md) for the causality limits.

## Final checks

| Check | Outcome |
| --- | --- |
| `bun run typecheck` | Passed in 9.201 s |
| `bun run build` | Passed in 1.106 s |
| `bun test frontend/src --timeout 30000` | 212 passed across 59 files with 1,455 assertions in 20.58 s |
| Full locked Rust suite above | 896 passed, 14 ignored, 0 failed in 3 min 14.567 s, excluding two nested filtered subprocess summaries |
| Separate test binary rerun after review | 12 passed in 1.990 s covering both blockers, live scope, Codex preparation, authority, same-version drift, Claude fallback, proposal bounds and probe cleanup |
| `scripts/context-mode-continuity.py` | Passed in 22.494 s with Codex and the local daemon, plus the multi-member protocol fixture |
| `scripts/execution-continuity.py` | Four scenarios passed in 15.046 s with and without restart, with zero or 9,130 characters of partial output |

The Codex real-bundle check started with a missing 2.2.1 registration, exercised Refresh twice and kept the corrected files byte-stable across restart and preference changes. The native CLI warned that temporary CODEX_HOME prevented helper PATH aliases. MCP listing still succeeded. The migration retained CODEX_HOME, the approval mode and deferred tool policy. A second case preserved both files when removing a hook could change another hook's approval position. A separate scenario changed manifest versions on copies to simulate 2.2.13 and 99.1.0. The running daemon adopted both without an explicit Refresh after the prior directory was moved away. The server bytes in that scenario were from 2.2.14.

The concurrency scenario renamed an inactive package fixture and requested disable, enable and Refresh while three members and their Lead waited at a barrier. Each member finished with one attempt and a report. The successor ran once in the same native thread. The interruption scenarios verified two total dispatches per session, with the original input never repeated. They did not replace an executing vendor server or interrupt a real provider request.

No release was published and the installed daemon and live runner profiles were left intact. A restart of the old binary alone will not activate these changes.
