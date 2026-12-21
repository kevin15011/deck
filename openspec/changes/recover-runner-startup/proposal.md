# Recover from incomplete runner startup

## Why

Deck can reject a valid message before sending it. A pending optional Codex MCP registration can exhaust the entire startup deadline. Claude can restart its bridge twice for one inconclusive subscription response and suggest unrelated sign-in repairs.

## What changes

- Remove MCP readiness checks from connected Codex message delivery. Two failed preparations never reached turn/start. Preserve role and approval enforcement independently of server health.
- Let Claude refresh incomplete plan information within the same startup. Report the remaining blocker accurately.
- Preserve the subscription-only policy from `claude-runner-parity` and the runtime ownership rules from `context-mode-runner-management`.

## Scope

Only pre-dispatch runner preparation, including reuse. No credential, account, persistent configuration, queue format, or model changes. No automatic replay of uncertain input.

Extend the no-discovery dispatch contract to Claude and OpenCode. Do not remove account checks, role limits, endpoint ownership checks or native tool registration.
