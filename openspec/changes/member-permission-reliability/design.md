# Permission audit and repair

## Evidence

At base 7bd7bc63 all eight failed Antigravity Apply attempts recorded one generic policy refusal each. Read failures were uncorrelated, not explicit read denials. Both the raw tool and the request input are absent from the counters. These records cannot establish a unique historical cause.

| Member path | Shell and native files | Gap and decision |
| --- | --- | --- |
| Codex (native/prepare.rs, codex_member.rs) | Read-only sandbox for investigators and reviewers. Other roles use the admitted project policy. | Keep sandbox restrictions. Match the exact session MCP inventory, including bounded inspection. |
| Claude (claude_member.rs, bridge/claude.ts) | Trusted Read, Glob and Grep. Writable members get Edit and Write. Apply gets Bash. | Do not add unrestricted Bash to read-only SDK profiles. Offer the shared member inspection surface. |
| Antigravity (agy_member.rs, agy_approval.rs) | Native file permissions are validated by Deck. Trusted Apply requests shell review, with fresh approvals in macOS host context. | Accept validated local edit variants. Keep original command bytes for review. Ignore only verified path text in token heuristics. Categorize denials without raw inputs. |
| Connected OpenCode (connected_opencode/runtime.rs, execution.rs) | Native deny rules take precedence. Reviewers lack Bash. | Keep native deny and member inventory restrictions, require trust for YOLO. Include the common inspection capability. |

## Boundaries

Provide a member-only, authenticated MCP equivalent to routine terminal reads. Implement ls, cat and literal grep on pinned project descriptors. No shell evaluation, execution of project files, recursive traversal, arbitrary option passthrough, hidden configuration, credential stores, symlink traversal or writes. Limit request, file and response sizes. Revalidate trust, role, attempt, current project and authority before access and before returning data. Preserve the existing restricted Git inspection path. Advertise the capability in member instructions including resumed work. The general shell still uses existing review and protected Git policies.

On Antigravity, enforce one consistent local edit target and validate known payloads. Preserve conflicting-target and protected-path rejection. Do not lower credential detection for arbitrary opaque arguments. Include bounded failure categories so a missing provider result differs from denied file access. Reject blank successful reports without repeating a prompt or losing partial text. Preserve cancellation and settlement order.

## Risks and rollback

Do not use a Bash string allowlist to confer read-only access. Provider execution cannot guarantee the absence of side effects from aliases, startup files or substitution. Use fixed operations instead. Keep role-specific escalation rules and external-file consent. A new member tool changes the native MCP inventory and requires matched validation on launch. Reverting the code restores the old inventory without rewriting history. No fresh permission can be inferred from earlier messages or task reports.

## Follow-up after a live Apply attempt

The member read succeeded. A native execute request failed before a review was recorded. The old counter conflates missing one-shot options, input format, credential heuristics and cwd. It cannot identify the exact command. Avoid speculative approval. Normalize only explicit aliases and inert metadata, preserve command bytes and reject conflicting copies. Permit an exact project directory or child cwd only with accurate review context. Maintain one-time review for macOS host shell. Trusted local inspection should not require a terminal. Resolve absolute and dot-relative project paths to the same descriptor walk for every adapter. Never grant external file or shell rights based on trust alone. Rollback only changes request classification. No stored consent migration.

The existing confined Git inspection endpoint applies to all trusted member runners. Keep it out of Lead and untrusted bridge inventories. The live bridge revalidates project identity and authority. OpenCode preserves native ask and deny rules. Shell launch and Git writes are separate operations.

## Shell access across trusted roles

Keep Codex native read-only execution for investigation and review. Antigravity and Claude may submit Bash from any trusted member. Use one-shot review for analysis or review roles when a host shell lacks a read-only sandbox. No ambient permission or replay follows a denial. Apply members retain existing session permissions. OpenCode forwards effective native Bash rules to the trusted session for review while preserving user denies and unrelated edit restrictions. Project binding, current attempt and protected Git handling remain prerequisites. A role is not proof that an arbitrary script has no side effects. A host command can modify files and must be shown faithfully when reviewed.

Validate independent copies of Antigravity commands and cwd, ignoring only typed scheduling or description fields. Reject conflicting command bytes and invalid targets. Keep private strings out of diagnostics. Support continued operation after rejection without auto-resending a turn. Roll back via scoped adapter changes, with no permission migration.

## Shell contract at the ACP boundary

Extract the exact command and project directory from native arguments independently of presentation and scheduling fields. Compare repeated representations for agreement, including aliases and partial copies. Do not infer a command from human-readable titles or tool output. Preserve the native request ID, one-shot response, project authority and protected operations. Never generalize this behavior to arbitrary execute-class MCP calls. Unexpected non-executable provider additions may require a one-time review, never a reusable grant. Prefer specific static reason categories over retaining the wire payload. Rollback is scoped to the adapter. No changes to stored formats or global runner settings.

The shell privacy scan recognizes unquoted shell metacharacters as word boundaries only for local-path classification. Preserve quoted delimiters, identity bytes and the actual reviewed command. The native Bash relay must carry a complete validated 200-byte ACP tool ID, with the existing smaller generic relay limit unchanged.

## Session YOLO follow-up

The admitted session mode governs native shell approval. Remove macOS, writable-role and project-subdirectory conditions from automatic handling of otherwise authorized foreground commands. Retain native sandboxes, command and working-directory validation, read-only tool restrictions, live trust, unique identities and protected Git checks. Confirmations for actions that discard work remain mandatory. Do not create reusable grants. Ask first retains fresh review on macOS and for read-only roles. Codex already uses never under YOLO and retains its sandbox. Rollback is a code revert with no permission or preference migration.

OpenCode v1.19.1 uses [metadata.command](https://github.com/anomalyco/opencode/blob/v1.19.1/packages/opencode/src/tool/shell.ts) for Bash and shell directory requests. Permission patterns are selectors. Never reconstruct a shell command from them. Keep native rule order and route member Bash allows through the host for one-time handling in trusted YOLO. Missing commands and protected Git still need review, with no reusable identity. Keep explicit native denials effective.

## Private shell authorization in YOLO

Decide one-time execution after checking admission, live ownership, provider options, agreement of command copies, scope, canonical working directory, internal bearer exclusion and protected Git. Keep opaque argument and display text heuristics on the path that sends arguments to review. A native one-time reply must contain no arguments and create no stored grant. A denied command must not be retried automatically. Roll back by restoring the prior ordering. No changes to storage, provider settings or task selection.

## Explicit ACP execution options

Normalize boolean IsDaemon and BypassSandbox in both command envelopes. Omitted fields do not conflict with explicit values. Reject contradictory copies and malformed types. The runner owns enforcement and process lifetime. Only the trusted live member path may use its existing YOLO one-shot decision, including for flagged requests. Other modes must expose the flags with exact command and directory in one-time review. No reuse of command grants for changed execution options. Keep bearer protection, protected Git review, cancellation and identity checks. Avoid recording private commands in diagnostics. Rollback restores the previous flag policy without a migration.
