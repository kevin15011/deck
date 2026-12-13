# Execution continuity decisions

## When the Lead stops

A session contract grants a member its scope at admission. A transport exception changes knowledge of the Lead outcome. It cannot create a user cancellation. Check session, project, authority root and attempt, task, contract generation, permissions, revocation and current execution identity at every existing admission and release boundary. Do not create any new authority.

| Cause | Active members and approvals | Pending work |
| --- | --- | --- |
| Lead communication failure, process loss or normal end | Preserve valid independent attempts and their decisions. Invalidate only responses owned by the stopped Lead. | Keep admissions and recheck authority before dispatch. Deliver terminal results under the original stable outcome identity. |
| Explicit root stop or authorization loss | Stop affected scopes, prevent late responses and keep ownership until confirmed settlement. | Cancel requested scope or deny invalid admission. |
| Explicit task stop | Protect sibling work and preserve partial output. | Cancel only the selected attempt. |
| Browser disconnect | No execution state change. | Reconnect to durable history. |
| Restart | Treat unconfirmed processes as occupied. Reconcile actual ownership before releasing slots. Preserve decision history. | Never replay an interrupted attempt. Claim the next eligible input once after settlement. |

Keep non-session developer cleanup isolated. The absence of a Lead must never approve an operation. Preserve member origin checks even when a different Lead turn runs next.

## Protocol boundaries

Codex shared stdio requires a single reader, unique pending RPC IDs and a bounded ordered mailbox per leased thread. Coalesce only compatible contiguous text from the same generation, thread, turn, item and phase. Preserve request, decision, terminal and ordering boundaries. Use bounded spill or explicit overload handling, with an independent terminal cause delivered after accepted events. Do not wait indefinitely on a slow route or treat a detached receiver as process death. A true reader or protocol failure invalidates the shared process. Maintain process-group and credential ownership until settlement.

Only explicitly nullable informational Codex fields may lack an identity. Keep RPC replies separate. Require correlated requests, content, effects and completion before mutation. Ignore stale traffic only with proof of prior settlement. Reject malformed or conflicting identities. Claude SDK uses session, request and stream identities. OpenCode uses scoped session and message events plus server state. Antigravity uses ACP session updates and JSON-RPC correlation. Keep each native verifier and translate only validated outcomes into common settlement policy.

## Configuration lifetime

Pin launch preferences (global model and effort, UI, other projects) to the admission. Re-evaluate for new launches. Package replacement alone invalidates future reuse. Retain active guards on effective sandbox, permissions, trust, hook and MCP authority changes, role, executable integrity, credentials and revocations. Unknown changes fail closed. Keep secret-free category and identity evidence on the affected attempt. Avoid copying provider payloads or credential fields to diagnostics.

## Diagnostics and recovery

Use durable receipt and task identities, generation and provenance. Add bounded causal metadata to failure records. Preserve first cause across shutdown. Distinguish full queues, closed receivers, process exit, parse failure, explicit stop and unconfirmed ownership. Show recovery guidance using the recorded lifecycle. Never claim historical channel saturation from the generic reader error.

## Operational decisions

| Signal | Active attempt | Next admission |
| --- | --- | --- |
| Codex global model or reasoning preference, UI state or unrelated project registration | Keep the admitted model and authority | Resolve the assignment against current launch inputs |
| Package replaced under the same name or version | Keep the current lease through settlement | Compare optional runtime files before reuse |
| Changed effective role, sandbox, permission, provider, hook or MCP declaration | Fail closed on a changed policy digest. Report only category names | Require current qualification and current trust |
| Project trust | Check the active Codex project and its ancestors. Keep Deck grant and scope checks | Revalidate trust before dispatch |
| Credential files and binary replacement | A changed file alone cannot prove a provider revoked a credential. Keep existing authentication, scope and grant checks | Invalidate incompatible launch identities and requalify |
| Optional direct Context Mode server with indeterminate status | Before dispatch, retire the first thread and try once with that server explicitly disabled. Require a disabled, empty inventory if advertised. A required server or ambiguous configuration blocks launch | Retry normal discovery. Never retain an isolated runtime |

Deck records dispatch intent before native delivery. The recovery boundary is the last definitely unsubmitted input. A Codex receipt with dispatch intent never returns to the queue automatically, even when the acknowledgement is missing. Startup interrupted before that boundary can retain its original row after the lease settles. Session members must have no preparation, native identity, delivery, output or settlement evidence to remain unclaimed. A forced stop fences pending members. A normal shutdown stops workers and leaves unclaimed member admissions available for revalidation.

For dead OpenCode processes and retired Codex threads the final failed phase releases capacity. The first failure and decision state remain evidence of uncertain effects. A user can continue in the same session and inspect those effects before repeating any work. A live or unproven process still holds capacity.

## Transport limits

The shared Codex reader admits at most 8,192 frames or 16 MiB of estimated decoded storage per thread. A process has a 32,768 frame and 64 MiB budget. Half is reserved across possible siblings. The charge excludes process overhead, SQLite and application state. A stalled route cannot retain an unlimited number of asynchronous writers. Its first cause is outside the FIFO. Drain admitted frames in order, revoke ordinary writes and MCP authority, interrupt the exact turn and deny its pending requests. A loaded thread requires closure and a complete loaded-list check. If that proof fails, group termination takes priority over reuse.

A parked thread owns no approvals. Requests received before acknowledgement remain provisional until the returned turn ID selects their owner. A matching thread alone cannot authorize a reply. Uncorrelated resolution notifications and a genuinely ambiguous duplicate live RPC ID fail closed. Real shared pipe loss can still interrupt every route using that process.

The additive execution_issues table retains first-cause diagnostics by session, owner and attempt. It records generation, origin, timestamp and elapsed time to the write. It does not store message bodies, credentials or raw provider events. The queue measurements describe the failing mailbox at closure and are not a continuous latency trace.

## Whole-daemon shutdown

Leave five seconds of the existing fifteen-second drain deadline to reap stalled shared processes. After ten seconds of graceful shutdown, interrupt only the registered processes with owned handles. Keep the original drain future and worker ownership until settlement. Never signal a recovered numeric PID based solely on a stored receipt. This escalation requires a daemon shutdown request. A browser disconnect or a single failed Lead cannot trigger it.
