# Verification and delivery

- [x] Compare actual CLI behavior against the current Lead and member adapter and reproduce #15.
- [x] Replace legacy probes and execution paths, retaining authority and history boundaries.
- [ ] Check both roles with controlled events, approval, cancellation, reconnect and restart with queued work.
- [x] Verify the actual 2.x executable and document the parity matrix, limitations and upgrade path.

## Local verification

The macOS filtered Cargo checks for OpenCode, identity, context mode, member integration and maintenance passed 42 cases in 8.03 seconds (29.78 seconds including the incremental build). The scripted ACP peer rejects unconfirmed roles, preserves the selected native session on resume and exercises both new and resumed operations. The live queue and the reopened store each deliver the next prompt once. A lost acknowledgment remains uncertain during shutdown until the new host confirms process exit. The stopped attempt does not replay.

The earlier red checks captured an unsupported plain catalog, unrecognized 1.x maintenance status and a sorted policy losing its ordered representation. The real CLI results and remaining qualification gaps are in docs/opencode-v2-parity.md. Live reconnect and end-to-end paid-provider tests are outstanding.
