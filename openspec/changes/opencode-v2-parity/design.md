# OpenCode 2.x parity

Probe version before discovery or execution. Use the verified 2.x CLI and protocol with an isolated per-runner transport. Carry the admitted project, assignment, model and attempt into each operation. Validate event ownership before changing a receipt. Retain native session identifiers only across compatible launches. Fail explicitly on unsupported protocol or inconclusive authorization. Never fall back to the 1.x server, share a global service with unrelated sessions or infer success from disconnect.

Use existing queue and settlement paths from execution-continuity and existing member-permission-reliability checks. Test the protocol with a controlled local provider and an isolated real CLI. Exclude secrets from diagnostics. Document upstream limitations. Revert through a reviewed code change if needed, preserving stored conversations.

## Transport evidence and decision

An isolated 2.6.7 process returned HTTP 200 with HTML from the old health, config, agent and session routes. Successful HTTP status alone cannot attest the protocol. Use the bounded ACP stdio interface with a dedicated process per active attempt. Require initialize, check capabilities, bind the scoped MCP bridge to session/new or session/resume, and confirm the selected model via session/set_config_option before sending input. The CLI exposed model and mode under configOptions. It also exposed effort for a model that supports it. Reject unsupported requested values and never substitute a different model silently.

Route permission requests through Deck with the exact session and live attempt identities. Require matching request IDs and reject unsupported payloads. Keep the native session ID separate from the prompt request ID. Do not redispatch on loss of the response. Validate both real CLI framing and controlled approval, cancellation, and recovery cases. Keep credentials and session data out of test evidence.

## Startup and reuse

Each process serves at most one active attempt. Members start fresh. After a clean Lead turn, Deck may retain the isolated process for a bounded time for the same Deck session and native thread. Require acknowledged session closure, no outstanding work, and matching launch inputs, permissions, tools, trust, project and executable. Retire on uncertainty, cancellation, expiry, session retirement or shutdown. Disconnect the previous bridge before parking. Record the PID for the new attempt, bind its own bridge, resume, confirm selections and revalidate authority before claiming input. A failed warm start may fall back once before claim only after confirmed cleanup.

Share equivalent discovery work and bound successful catalog reuse. Preserve native permission checks. Load optional MCP servers through native configuration so their connection checks stay off the critical path for opening an ACP session. Keep the attempt-specific Deck bridge in the ACP handshake.

## Session command consent

Use Deck's existing PermissionScope, host-issued option IDs and delivered-grant provenance. An OpenCode shell scope uses category `opencode_shell`. The UI prefers `command_family` for supported requests and allows exact consent. A family lists executable names or bounded tool/subcommand pairs. Render the actual command and working directory with credential filtering. Explain that a project working directory does not sandbox file arguments. Do not default to all Bash commands.

Only a verified shell tool with a literal, unambiguous command can qualify. Resolve workdir or cwd relative to the session root, preserving the real target and binding exact material. Validate matching tool inputs and consider the actual command when evaluating native restrictions. Selectors, titles and execute classification cannot establish command identity. Unexpected execution controls, untrusted paths and protected effects cannot inherit family consent. Restrict shell parsing to literal syntax. Account for each pipeline and chain segment, including wrappers. Preserve the narrower read modes of sed and find. Reject interpreter dispatch, redirection to files, substitution and helper-launch flags for family matching. Use the configured RTK executable only. Keep Claude's automatic classifier unchanged.

Bind approval to project, canonical session and generation, grant revocation, role, assignment revision and runner evidence. Use session grants for both the Lead and eligible member attempts. Check each source for delivery and authority at lookup and dispatch. Reconsider pending siblings on delivered consent. Do not promote legacy identities into family consent. A native ask can only be satisfied by user consent within its authorized scope. Denials and mandatory reviews take priority. Return one-invocation ACP replies. Persist no native automatic approval. Rollback must not broaden old grants or make historical records unreadable.
