# Context Mode incident evidence

Use the effective runner home and the attempt's launch record when diagnosing a failed turn. A current package version alone cannot establish what a past process loaded. These observations refer to Deck source at `9381c467` and the session incident on 2026-12-11. Times below use Bogotá local time.

## Codex configuration drift

The user reported 2.2.13 at the incident. Later inspection found an enabled `context-mode@context-mode` plugin with 2.2.14 on disk. The direct MCP entry in `config.toml` still selects a missing 2.2.1 `server.mjs`. Four user-file handlers in `hooks.json` select the missing 2.2.1 `hook.mjs`. Their events are SessionStart, UserPromptSubmit, PreToolUse and PostToolUse. The Node executable still exists.

The installed plugin declares a relative MCP server and four handlers rooted at `${PLUGIN_ROOT}`. Those declarations overlap the direct registrations. Two declarations are evidence of a collision risk. Actual double delivery requires evidence from the runner, including enablement, trust and Deck's launch overrides. Codex can skip untrusted plugin hooks. See [Codex plugin loading](https://developers.openai.com/plugins/build/plugins) and [Context Mode installation](https://github.com/mksglu/context-mode/blob/main/docs/install/codex.md).

At this revision `frontend/src/configuration.tsx` uses the same GET for initial display and Refresh. `context_mode_runner.rs::inspect_runner` only observes. Its mutation handler has separate install, update and migration paths. A GET cannot repair this stale registration. The UI and handler enumerate three runners while `session_contract.rs` admits OpenCode too.

The stale-server detector recognizes the removed bundle but rejects an additional `env` field before Update reaches cleanup. The observed environment contains exactly `CODEX_HOME` matching the inspected home. The installed vendor CLI can produce this shape. The direct entry also contains tool omission and approval policy. A safe migration must validate their values and preserve policy, not just extend the list of accepted keys. The vendor's cache-only cleanup uses a broader match than the ownership check required here.

## Other runner gaps

OpenCode discovery and connected startup require a qualified executable. The shell package discovered in this incident belongs to a different release line. Settings omitted OpenCode entirely. Attesting the Deck MCP connection alone cannot establish Context Mode readiness. A selected binary override may differ from the shell package.

Antigravity's host MCP file was empty. The existing adapter tries to parse it as JSON, and its install and update operations both register the same package-on-demand command. The runner receives a separate list of MCP servers on ACP session creation and resume. An unrecognized alias cannot gain tool authority from a global registration.

Claude Code's inventory can report a user installation even if the SDK launch uses different effective settings. The SDK bridge includes the Context Mode namespace in its allowlist unconditionally. The reusable process key misses the selected plugin registry and package files. Neither an enabled flag nor an allowlist entry demonstrates a successful tool call.

## Failure boundaries

| Observation | What the evidence establishes | Evidence still needed for attribution |
| --- | --- | --- |
| Starting Lead | Native startup includes hook inspection and MCP readiness. The inventory retries unresolved startup states. | Phase durations and the server that delayed this turn. |
| Optional MCP runtime could not be verified before dispatch | `native/mcp.rs` rejects an indeterminate optional inventory entry for a retained Lead. An explicit failed status is handled separately. Pending entries have a distinct deadline error. | Exact server, status and tool enumeration result. |
| Hook Failed | Running any of the four direct commands against the deleted bundle would fail. `native/hooks.rs` can suppress user hooks for particular launches. | Event source and effective hook policy for each failure. |
| Foreign member event identity | `codex_member.rs` rejects a mismatched supplied thread or turn identity. A present null field also fails this comparison. | The original method and identity fields. Keep checks for attributed output, effects and completion. |
| Native execution configuration changed during the turn | `session_roles.rs::Role::verify` checks captured configuration and its normalized policy. The failed attempt settled at 19:11:29.559. Codex configuration metadata records a write at 19:11:25.851. | The actual policy delta and writer. File timestamps establish proximity, not responsibility. |

One member had already settled with the foreign identity error at 19:11:25.434, before that observed write. The 2.2.14 cache appeared at 19:51:31. Its later existence cannot establish the version loaded by these members. Rebuilding the old task from saved source did not produce a terminal member report.

## Related tools

Deck installs [Playwright CLI](https://github.com/microsoft/playwright-cli) via `@playwright/cli`. Its CLI and browser installation are separate, and a CLI version probe cannot verify browser startup. [RTK](https://github.com/rtk-ai/rtk/blob/develop/docs/guide/getting-started/supported-agents.md) has runner integrations as well as a binary. [Codebase Memory](https://github.com/DeusData/codebase-memory-mcp/blob/main/docs/CONFIGURATION.md) has a project index and watcher in addition to its MCP service. A shared lifecycle must retain these distinctions.

## Local transport experiment

The first implementation of the shared probe was exercised independently with the host's locked Rust dependencies and Node v24.19.0 in a fresh temporary home per server. The two fixture tests and the installed-package run passed in 11.19 seconds. Under heavy CPU load an earlier six-second deadline expired on a valid package. The local diagnostic now has a twelve-second limit. A timeout leaves readiness unverified. This diagnostic must stay off the unchanged dispatch path.

| Bundle inspected | MCP initialize | tools/list | Active runner version |
| --- | --- | --- | --- |
| Codex cache 2.2.14 | context-mode, dev | 9 tools | Unknown |
| Claude cache 2.2.7 | context-mode, dev | 9 tools | Unknown |
| Claude older cache 2.2.4 | context-mode, dev | 9 tools | Unknown |

The three catalogs contained ctx_batch, ctx_doctor, ctx_execute, ctx_index, ctx_purge, ctx_resume, ctx_search, ctx_stats and ctx_upgrade. The probe sends no tool calls. A runnable old cache entry is a counterexample to treating successful package startup as proof of native selection. The checks establish transport behavior only. Native selection, runner tool exposure and unique hook delivery require separate evidence.
