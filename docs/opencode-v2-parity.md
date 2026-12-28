# OpenCode 2.x Support and Parity

Deck v2 supports **OpenCode 2.x exclusively** for connected Lead and member workflows. OpenCode 1.x is no longer supported for new launches. Existing stored conversations, receipts, and task history remain readable and are never deleted or replayed automatically.

## Upgrading from OpenCode 1.x

If Deck detects an OpenCode 1.x executable during model discovery, session startup, or Context Mode management, it refuses to launch and explains the 2.x requirement.

1. Upgrade OpenCode using your installer (for example `opencode upgrade`).
2. Confirm the version in your terminal:
   ```sh
   opencode --version
   ```
   Expected output is a `2.x.y` version (for example `2.6.7`).
3. Refresh readiness in **Configuration -> Runners** (or reload model selection in your session).
4. Reassign any session or member that still points to a model or variant unavailable under OpenCode 2.x.

Deck does not modify global OpenCode installations, credentials, or configuration files, and does not fall back to OpenCode 1.x.

## Issue #15 Regression (Model Discovery)

Earlier Deck versions invoked `opencode models --verbose` and parsed a sequence of identifier + JSON metadata blocks. OpenCode 2.x removed `--verbose` and emits plain `provider/model` lines.

- Discovery now invokes `opencode models --standalone` (without `--verbose`) after validating `opencode --version` is `2.x`.
- OpenCode discovery allows 20 seconds per command. Concurrent starts share matching probes. Successful version results are valid for up to five minutes for the same executable, and model lists for one minute for matching launch inputs. Explicit catalog refresh bypasses the model cache. Failed probes are never cached.
- On a cold start, Deck loads the model list and native permissions in parallel when the database exists. On first use, Deck runs these commands in sequence so only one process initializes the database. Concurrent permission queries can share a running probe. Each role applies its own rules.
- `connected_opencode::parse_models` parses plain `provider/model` lines all-or-nothing, preserving nested model IDs (such as `alpha/model/revision`), handling CRLF/LF endings and optional trailing newlines, and rejecting duplicates, blank internal lines, whitespace inside IDs, JSON lines, and malformed/control characters.
- Plain discovery emits empty `variants` lists. Explicit `thinking: "off"` or omitted `thinking` remain selectable; unavailable variants fail closed instead of falling back.
- Regression coverage lives in `crates/host/src/connected_opencode/tests.rs` (`v2_plain_catalog_preserves_provider_and_nested_model_ids`).

## Transport Decision: Bounded ACP Stdio (`opencode acp`)

OpenCode 2.6.7 returned HTTP 200 with HTML from the legacy `/global/health`, `/config`, `/agent`, and `/session` routes. Deck no longer uses the HTTP/SSE transport for OpenCode execution:

- Each active attempt has exclusive use of an `opencode acp` subprocess over bounded NDJSON JSON-RPC 2.0 stdio (`MAX_FRAME = 1 MiB`, `MAX_PROMPT_FRAME = 28 MiB`, partial-frame retention across cancelled `select!` branches). Members always start fresh.
- After a clean Lead turn and acknowledged `session/close`, Deck may keep up to four idle processes for up to 30 minutes each. Reuse requires the same Deck session, native thread and compatible launch inputs. A running background shell, unfinished tool or pending approval prevents reuse. Each warm start rechecks authority and confirms the selection. A failed resume may start cold once after confirmed cleanup, only before claiming the input.
- `initialize` requires `protocolVersion == 1` and `agentCapabilities.mcpCapabilities.http == true` before opening a session. Live steering (`Send now`) is enabled for connected Leads only when top-level `initialize` `result._meta.steering.supported === true`.
- `_session/steering` sends queued text to a running Lead only when the native configuration matches. Each request has a distinct JSON-RPC ID. Deck prefixes the text with the host input reference to prevent slash-command parsing.
- A matching `result.outcome == "injected"` confirms that OpenCode received the input. The model may read it on the next turn. Definite rejections return the message to the queue. Missing or ambiguous acknowledgments leave delivery unconfirmed and Deck never retries them automatically.
- Each change of ACP `update.messageId` starts a new segment. When a turn completes, Deck shows the last segment as the answer and preserves earlier progress.
- `session/new` and `session/resume` bind a fresh, attempt-scoped Deck HTTP MCP bridge via `mcpServers`. OpenCode starts optional stdio servers from `mcp.servers` in the launch configuration. Deck does not wait for an optional tool inventory before dispatch. An optional tool may still be unavailable on the first model step.
- `session/set_config_option` selects the exact Deck role via `mode` and confirms both the role and requested `model` (and `effort`/`thought_level` when requested) against returned `configOptions` before claiming or sending `session/prompt`. Unsupported values fail closed with no silent substitution.
- `session/prompt` keeps the native `sessionId`, Deck turn ID (`msg_...`), and numeric JSON-RPC prompt request ID distinct. Lost acknowledgments never retry.
- `session/request_permission` requests are correlated to the exact session, live attempt, unique wire ID, and unique `toolCallId`. Reused pending IDs invalidate the prior decision and answer `cancelled`. Responses select only unique `allow_once` or `reject_once` options (never promoting session consent to native `allow_always`).
- Cancellation sends `session/cancel`, drains up to the grace window, and always kills/reaps the full process group before releasing the storage lease.
- Legacy `OpencodeHttp` bindings and decisions remain readable in `native_identity::inspect` and `native_approval`, while `connected_opencode::admitted` requires `protocol == "acp"` and qualification `deck2-opencode-2.x-acp-v1`.
- The unreachable OpenCode 1.x HTTP launch path in `crates/host/src/opencode.rs` (`Runner::prepare_selected`, `guarded_macos_command`, `restrict_writes`) has been removed while keeping `Runner::prepare_codex`, shared read helpers, and existing test-only cleanup harnesses intact.

## Runner Parity Matrix

| Capability | Codex (`app-server`) | Claude Code (`stream-json`) | Antigravity (`agy acp`) | OpenCode 2.x (`opencode acp`) |
| --- | --- | --- | --- | --- |
| **Version gate** | `codex_version` | Native readiness | ACP `initialize` | `require_v2_version` (`2.x` only; rejects `1.x` with upgrade hint) |
| **Model discovery** | `model/list` | Bridge `catalog` | ACP `configOptions` | `opencode models --standalone` (plain `provider/model` lines) |
| **Transport** | JSON-RPC stdio | Bridge NDJSON | ACP JSON-RPC stdio | Bounded ACP JSON-RPC stdio with isolated Lead reuse |
| **Lead & member roles** | Both (`IndependentDedicated`) | Both (`IndependentDedicated`) | Both (`IndependentDedicated`) | Both (`IndependentDedicated`) |
| **Approval routing** | `CodexJsonRpc` + `DeckMcp` | `ClaudeSdk` + `DeckMcp` | `AgyAcp` + `DeckMcp` | `OpencodeAcp` + `DeckMcp` (historical `OpencodeHttp` read-only) |
| **Session continuity** | `thread/resume` | `--resume` | `session/resume` | `session/resume` (reseed on `-32602 "session not found"` before dispatch) |
| **Model confirmation** | Turn params | Launch flag | `session/set_config_option` | `session/set_config_option` verified against `configOptions` |
| **Restart recovery** | `native_reuse` + `codex_member` | `claude::settle_recovered` + `claude_member` | `agy::settle_recovered` + `agy_member` | `native_reuse::settle_waiting_roots` (Lead) + `codex_member::settle_recovered` (member) |
| **Legacy S4 `--opencode`** | N/A | N/A | N/A | Retired (fails closed; use connected sessions) |
| **Context Mode gate** | Managed | Managed | Managed | `probe_v2_version` (`2.x` only) |

## Permissions and account checks

In a trusted project, a session approval for a supported OpenCode shell command can cover a command family. The card shows the commands and working directory and lets you choose an exact match instead. For example, a family approval for `grep -n old src | head -100` also covers `grep -rn new tests | head -30`. A read-only `sed -n` range can change without another prompt. Editing in place requires a separate decision. A positive timeout can change under family consent.

Deck checks every segment against delivered approvals for the same session, project, working directory, role and runner assignment. The Lead and members have separate grants. File arguments can point outside the working directory. New commands, unsupported shell syntax and protected operations can still require review. Native denials take precedence. Each accepted ACP request receives a one-time response. Prior exact approvals keep their original scope.

The runner status check uses `auth list --format json --standalone`. Stored integrations and available models are separate signals. A provider can advertise public models without a saved account. Only the requested model can establish whether it will accept a specific turn.

The host inspects normalized configuration sources via `debug config --standalone`. It uses ordered permission arrays so a later wildcard denial cannot accidentally move before a specific allow. The selected native agent receives its system instructions and policy at launch. An unexpected mode, conflicting session identity or invalid permission source stops dispatch. The CLI can omit the session ID when resuming a known session.

## Verification and limits

- An isolated OpenCode 2.6.7 installation on macOS returned ten public model IDs with zero saved integrations. Plain model discovery started a background service. Standalone discovery avoided it.
- A loopback test provider received the chosen role instructions, streamed two text chunks and finished with `end_turn`. With a deny-all policy followed by a shell review rule, the model received only the shell tool. The CLI requested permission for a harmless print command. A one-time rejection prevented execution. A separate allow fixture completed the command. Resuming returned configuration options without repeating the session ID.
- The controlled Deck tests use a scripted ACP peer, the real store and the real session bridge for Lead and delegated workflows. This separates host dispatch and recovery checks from upstream provider availability.
- An isolated OpenCode 2.4.4 process advertised steering and returned `promptRequired` when idle. With a local test provider, it returned `injected` during an active turn and the next model request contained the queued text once.
- Live paid accounts, network reconnects and a production daemon upgrade have not been exercised. Native compaction and member steering remain unavailable. The plain catalog does not advertise model-specific reasoning choices.
