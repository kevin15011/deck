# Process ownership decision

Baseline 6d65335a. See crates/host/src/main.rs (background launch, host lock, launcher persistence and shutdown), update_supervisor.rs (restart and signed replacement), activation.rs and updater/service.rs under the same directory.

## Ownership

Use one long-lived Deck parent per managed user registration. A detached login command can leave the host in a service cgroup after its launcher exits. Direct foreground supervision loses the tracked PID on signed activation. A stable parent handles both paths without transferring update authority to the OS.

1. After verified installation, reconcile one user LaunchAgent (RunAtLoad, no KeepAlive) or systemd user service (default.target, Restart=no, KillMode=mixed). Use escaped absolute executable and state paths without shell evaluation or saved credentials. Keep opt-out separate from manager availability. Migrate existing installed builds explicitly. Never enroll development or isolated test instances. Disable future launches without unloading active work. Remove only owned registrations at uninstall.
2. Add an internal managed entry point in main.rs. Start one foreground host with browser opening disabled. Only the host holds host.lock. Keep manual launch unchanged. If a healthy manual instance owns the same state, exit cleanly. Retry transition contention within a bounded deadline. Report stale metadata, conflicting state or an occupied saved port without taking over.
3. Use a private Unix socket pair, independent of activation stdin and browser secrets. Give only designated host processes the child endpoint across exec or candidate spawn. Restore close-on-exec immediately on receipt. Version the protocol and reject incompatible managed handoffs before replacement. The parent remains resident across updates, reaps direct children and observes channel lifetime across overlapping hosts. Never launch a replacement solely because the initial child exited.
4. Route lifecycle commands by transaction and boot identity. Only the current host consumes stop requests. During handoff retain a pending stop until the committed or restored host acknowledges it. Preserve authenticated deck stop. Allow the existing 15-second drain plus activation settlement within the manager timeout. A deliberate stop exits cleanly until next login. On unexpected parent loss fence new managed activation, settle in-flight work where possible and report uncertainty. Never signal a PID from disk.

## Activation and crash recovery

Keep explicit activation and Later. After admission closes, recheck busy work, unresolved ownership and terminal confirmations. Never force an update. The updater holds the transition lock before releasing host.lock and serializes installation changes under the install lock. Preserve signed verification, private challenge, expected build, fresh boot, schema and UI readiness. Only the updater authorizes queue dispatch via go.

At baseline update_supervisor.rs calls plan.committed() before writing go. A crash in between can obscure the outcome. Before swapping, persist a versioned private transaction with the transaction ID, previous and candidate file identities, verified backup path and phase. Use atomic writes and sync the directory. Record prepared, replaced, ready, commit intent and acknowledged phases. Persist intent before clearing the old activation flag. Require durable candidate evidence of go receipt before dispatch. Retain the backup through acknowledgment. Replace launcher.json atomically with private permissions instead of truncating it.

Reconcile under transition and installation locks before any relaunch, including manual launch. Confirm no live owner before changing files. For proven precommit failure restore only the verified previous inode after fencing the candidate. For proven completion retain the candidate and finish cleanup. For ambiguous commitment, mismatched identities or failed restore, preserve evidence and surface recovery instructions. Never infer commitment from a port, PID or launcher file. Never replay an uncertain turn. The existing scheduler alone admits queued work after ownership settles.

## Rollout

Land compatible host and recovery support before enabling registration. Gate enrollment on isolated platform checks. If enrollment fails, retain manual startup and expose retry. To roll back enrollment disable future starts, let the current host settle and remove only the owned entry. Resolve pending transactions before downgrading.

## Implementation details

Protocol deck-managed-v2 requires activation recovery support on manual and managed replacements. The managed child waits for a boot-specific continue or stop decision before starting workers. Cold recovery takes transition, host and installation locks in that order. An installation-wide marker binds the pending transaction to its owning state directory so a second state cannot replace a pending installation. The Linux adapter validates the existing link and records its identity before accepting ownership.
