# Working Brief: Deck Self-Update System & `deck` Binary Transition

## Intent
Deliver a reliable, low-risk in-app self-update system for Deck and transition the executable/CLI command from `deck2` to `deck` (replacing Deck 1 as the canonical `deck` binary and release line), without repeating Deck 1's updater failures.

## Approved Product & Architecture Decisions
1. **Canonical binary & release line (`deck`, replacing Deck 1):**
   - Transition the deliverable binary and CLI command from `deck2` to `deck` (e.g., `dist/deck`, `~/.local/bin/deck`, and `deck` release artifacts on the `v2.x` release line so Deck 1 `0.x` installations do not collide or auto-upgrade unsafely without explicit migration).
   - Preserve Deck 1 -> Deck 2 migration detection and cleanup paths when upgrading on a host that previously ran Deck 1.
2. **Decoupled verification (no brittle runtime byte-for-byte checks):**
   - Cryptographic publisher signature + SHA-256 checksum verification applies **only** to downloaded release metadata and staged binaries.
   - Never validate user preferences, workspace files, or runner-owned files byte-for-byte during host updates.
   - Runner upgrades remain independent of host upgrades.
3. **Supervised activation, private readiness gate, and automatic rollback:**
   - Download and verify the candidate binary in the background while sessions remain active.
   - Activation occurs only at an idle boundary under a supervisor that retains the previous known-good binary.
   - The candidate must pass a transaction-bound private readiness check (expected `build_id`, fresh `boot_id`, state directory/schema ready, embedded UI and bridge usable, recovery/queue storage initialized) **before** pumping the message queue or committing activation.
   - Any startup crash, failed readiness check, or migration error automatically rolls back to the previous known-good binary.
4. **Restart UX ("Restart now" vs. "Later", no forced restart):**
   - After staging completes, offer **Restart now** and **Later**.
   - Never force-kill active agent runs. If work is active, show which session is busy and allow drafting/queueing to continue.
   - Choosing **Later** persists across tab closure and ordinary restarts, surfacing a persistent **Update ready** action in the main UI and in **Settings → Application** (showing running vs. staged version and manual restart location).
5. **Session & database compatibility:**
   - Additive, backward-compatible SQLite schema evolution within the rollback window (the previous binary must remain able to read/write post-migration state without dropping unknown fields).
   - Preserve session/task IDs, native thread IDs, partial responses, recorded decisions, and queue idempotency keys across restarts; never auto-replay an interrupted/uncertain turn.

## Non-Goals
- Automatic in-place upgrade of Deck 1 (`0.x`) daemons via Deck 1's legacy updater.
- Coupling runner CLI upgrades (Codex, Claude, OpenCode, Antigravity) to Deck host updates.
- Forcing immediate restarts during active agent turns.

## Sequenced Increments
1. **Increment 1 — Compatibility Baseline, `deck` Binary Rename & Release Foundation:**
   - Add immutable build identity (`build_id`, `boot_id`, version, target) and transaction-bound startup readiness mode that defers queue pumping until activation commits.
   - Make SQLite schema/record loading forward-compatible within the rollback window (preserve unknown fields, allow compatible newer minor schema revisions, keep strict guard only for declared breaking schema versions).
   - Transition the user-facing binary/command from `deck2` to `deck` (build scripts, `dist/deck`, CLI/install paths, and references) while keeping tests green and Deck 1 migration intact.
   - Add signed single-binary release packaging/verification primitives (manifest schema, SHA-256 + Ed25519 signature verification).
2. **Increment 2 — In-App Updater, Supervised Activation & Rollback UI:**
   - Background release check, staged download + verification, and authenticated update API (`GET /api/update`, `POST /api/update/stage`, `POST /api/update/activate`, `POST /api/update/defer`).
   - Supervised activation with private readiness probe and automatic rollback to previous known-good binary.
   - UI in main header/banner + **Settings → Application** ("Update available", "Restart now / Later", persistent "Update ready" affordance, busy-session visibility, and failure/recovery guidance).
   - End-to-end two-binary verification (reconnect, draft/auth preservation, queued message runs once, rollback on candidate failure).

## Status
- Working Brief created.
- Increment 1 completed and verified (39 focused Rust tests, browser restart canary, frontend typecheck).
- Increment 2 completed and verified (Rust `self_update`/`standalone_startup`/`updater::`/`shutdown_tests`, `npm run typecheck`, 170 frontend unit tests, and Chromium rollback canary preserving origin, auth, draft, and single queue dispatch).
