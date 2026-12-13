# Runner tool lifecycle

Deck reconciles what each eligible runner can load. A package manager owns package selection, a runner owns execution and hook trust, and Deck owns its intent and launch policy. Operators can use Refresh without installing a package, granting trust or restarting a session.

## Installation decision

Use a hybrid model. A single global installation cannot express two native plugin identities, hook trust or per-runner settings. Independent copies for all clients multiply updates and cannot solve an MCP-only client's missing offline entry point. Retain native plugins when the host can resolve them. Use a local package in a private Deck prefix when a managed transport needs a stable launch target. Do not take ownership of a user's global npm installation. Keep Context Mode data outside uninstall and rollback.

| Runner | Package authority | Execution boundary | Evidence to collect |
| --- | --- | --- | --- |
| Codex | Native marketplace and plugin manifest | Resolve the same role home for startup, policy and hook inventory. Keep plugin-relative commands. | Selected server, initialized tools, hook source, enablement, trust, and duplicate event handlers |
| Claude Code | User-scope native plugin inventory and marketplace | SDK launch permissions and settings sources decide what can be exposed. Avoid a second manually injected copy. | Native scope, selected plugin path, effective SDK server and tools, hook availability |
| OpenCode | Native package plugin where supported by the installed CLI | Account for merged config, environment, project, file plugins and the isolated Deck invocation. Respect the member tool boundary. | Actual selected package, effective server/tool registration and plugin events supported by that version |
| Antigravity | Local MCP package for Deck, independent native registrations remain external | Use a qualified ACP alias. Reject unknown aliases. Do not give the host home or private stores to a sandbox. | Local entry point, MCP handshake and available tools. Mark unavailable plugin events as unsupported. |

The native execution contract at this revision admits these four runners. A binary listed for maintenance alone does not imply an execution adapter. A future runner must declare its capabilities and fallback behavior. See [Codex plugins](https://developers.openai.com/plugins/build/plugins), [Claude plugins](https://code.claude.com/docs/en/plugins/manifest-reference), [OpenCode plugins](https://opencode.ai/docs/plugins), [Antigravity settings](https://antigravity.google/docs/settings/?tab=cli) and [Context Mode setup](https://github.com/mksglu/context-mode/blob/main/docs/install/README.md).

## One decision per runner and execution scope

1. Store explicit Deck intent once per runner. Default to following existing native settings. A disabled native plugin or a trust restriction always wins over an enable request. Never auto-install on discovery.
2. Discover the selected binary, package metadata, source, available local versions and candidate entry points. A directory name or highest version cannot overrule native selection.
3. Parse declared plugin, MCP, and hook configuration separately. Keep evidence of competing sources even when the native list collapses duplicate names.
4. Resolve effective launch policy from intent, configuration, project trust, role, runner capability and isolation. Block ambiguous optional registrations. Never weaken the session bridge, read-only restrictions or approval rules to obtain a green status.
5. Record what a runtime actually reports. A launch argument, manifest version or process start cannot prove the loaded version. Expose unknown explicitly and distinguish an older active generation from a newly selected one.
6. Bind verification to the runner, home, scope and observed artifact generation. Require bounded initialization, expected tool discovery and hook evidence appropriate to that runner. A successful package listing does not attest to tool execution. Discard late results from a replaced generation.

Use a common observation and action coordinator under the existing external tools boundary. Adapters resolve native facts, perform supported operations and contribute their launch inputs. Keep host tool switches in their existing store. Codebase Memory needs project index and service evidence, RTK needs per-runner integration evidence, and Playwright CLI needs a runnable CLI and browser. Share invalidation and diagnostics, while preserving independent permissions and update mechanisms.

## Read and write boundaries

Keep the existing API version, runner route and Codex alias. GET returns a passive snapshot. Explicit actions use the existing guarded POST path. Preserve the action request validation, effect gate, host persistence gate and installer serialization.

| Operation | Permitted effects |
| --- | --- |
| Refresh | Observe locally, invalidate stale attestations, reconcile provably owned local drift and probe eligible trusted components. No installation, new approval or registry dependency. |
| Repair | Recover a partial operation or apply an explicitly confirmed migration. Re-read ownership before writing. |
| Install and Update | Use the designated channel for the selected integration. Verify the resulting installation independently of the command exit status. |
| Disable and enable | Change Deck intent for future eligible launches. Preserve native user choices. |
| Uninstall | Remove unchanged Deck-owned registrations and artifacts only. Retain shared dependencies in use, native external installations, marketplace siblings, user data and credentials. |

Separate current facts from available updates. Cache remote version checks outside the dispatch path. Offline use of a locally verified package remains available. Settings must distinguish disabled, blocked, incomplete, unverified, degraded, verified, and pending adoption. Show a recovery action relevant to the failing capability.

## Safe migration and recovery

Recognizing a vendor-generated registration does not prove who installed it. An external Codex registration with no ownership evidence requires one explicit Repair before Deck can migrate it. Startup, periodic reconciliation and Refresh report the pending choice without editing either file. An unchanged fingerprint on a previously repaired entry permits subsequent path updates. Keep that evidence separate from the installation receipt that authorizes package removal.

For the Codex incident, classify direct MCP and hook entries by the entire known generated shape, canonical plugin ancestry, event, matcher, agent, command, and allowed fields. A matching name or cache prefix alone is insufficient. Prefer removing redundant owned projections in favor of a qualified native plugin. Where the installed runner requires a direct registration, resolve it from its selected bundle. Never manufacture trust hashes or silently approve new code. Leave disabled, ambiguous, modified or third-party entries untouched and explain what needs attention.

Serialize by affected installation across processes. Capture preimages, file identity and expected content, avoiding symlink traversal and unbounded reads. Write private durable recovery data before the first change. Stage files beside their destination, compare current ownership again and atomically publish. Verify postconditions before discarding recovery state. Roll back only unchanged writes from that operation. Retain a resumable conflict if a user has edited a target or the vendor cannot undo an operation. Never hold a store lock across child processes or asynchronous I/O.

## Drift and continuity

At daemon startup and after lifecycle actions, reconcile local state and pending journals. Recheck bounded file identities on local change, before reuse or launch and after initialization failure. Include manifest selections, command targets, hook definitions, active package files and relevant runner settings. Atomic replacements and same-version repairs must invalidate stale evidence. Avoid network, package scans and per-turn probes on the unchanged path.

Use a separate generation for reusable process inputs. Advance it and drain idle processes when relevant inputs change. Active leases complete under their existing launch authority. Reject a stale lease at re-park and check again on checkout. Defer owned changes that would invalidate an active attempt's checked inputs until it is safe to apply them. A genuine change to policy, role, executable identity, approval or trust still revokes authority. Do not mask arbitrary TOML changes to keep a task alive.

For an optional initialization failure, only continue after isolating the failed capability. Unknown executable tools remain unsafe until excluded or verified. A bounded cold retry is permitted only before dispatch. Never resend an admitted input after uncertain delivery. Preserve thread identity, partial output, decisions and queue ownership. A foreign turn completion or attributed tool request is never accepted as the current turn. Release only confirmed settled owners and service a queued successor once, including after daemon recovery.

## Verification and rollout

Exercise the acceptance scenarios against isolated homes with deterministic local transports before running qualified native probes. Verify active and queued execution across startup and restart, including negative identity and permission cases. Record which runner, command, version, hook events, and tools were actually observed. Keep unsupported features and unexecuted scenarios visible. Independent source review and the complete project checks precede any release.
