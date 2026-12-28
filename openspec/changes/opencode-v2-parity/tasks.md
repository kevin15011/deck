# Verification and delivery

- [x] Compare actual CLI behavior against the current Lead and member adapter and reproduce #15.
- [x] Replace legacy probes and execution paths, retaining authority and history boundaries.
- [ ] Check both roles with controlled events, approval, cancellation, reconnect and restart with queued work.
- [x] Verify the actual 2.x executable and document the parity matrix, limitations and upgrade path.

## Local verification

The macOS filtered Cargo checks for OpenCode, identity, context mode, member integration and maintenance passed 42 cases in 8.03 seconds (29.78 seconds including the incremental build). The scripted ACP peer rejects unconfirmed roles, preserves the selected native session on resume and exercises both new and resumed operations. The live queue and the reopened store each deliver the next prompt once. A lost acknowledgment remains uncertain during shutdown until the new host confirms process exit. The stopped attempt does not replay.

The earlier red checks captured an unsupported plain catalog, unrecognized 1.x maintenance status and a sorted policy losing its ordered representation. The real CLI results and remaining qualification gaps are in docs/opencode-v2-parity.md. Live reconnect and end-to-end paid-provider tests are outstanding.

## Session command consent
- [x] Verify actual ACP inputs and scope mismatch using redacted receipt shapes.
- [x] Add role-bound consent to the OpenCode request, delivery, reconsideration and release paths.
- [x] Validate literal families and reject ambiguous or protected execution.
- [x] Display the authorized families and support exact selection in the permission card.
- [x] Exercise Lead, members, revocation, pending requests, restart, isolation, protected operations and UI selection.
- [x] Review the authorization boundary and record the final verification evidence.

The independent review identified cancellation, directory changes, wildcard denial, display fidelity and pagination issues. After repairs, the targeted permission checks passed 11/11. The frontend permission checks passed 13/13. The full package checks passed across invocations with 1,098 cases and 14 ignored. Six AGY subprocess timeouts passed in isolation. One frontend draft timeout also passed on retry. Validation used an isolated ACP peer and a read-only classifier simulation. Live provider behavior remains unverified.
