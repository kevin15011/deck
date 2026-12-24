# Design

## Identity policy

Separate three questions: is this a valid historical binding for the session; does the registration describe the open folder; has the user authorized this historical binding for this registration. Stored session identity and durable snapshot relationships use exact equality.

| Recorded session | Registration and live folder | Outcome |
|---|---|---|
| Exact volume binding | Same UUID and inode | Continue |
| Exact legacy binding | Same device and inode | Continue |
| Exact legacy binding | Device changed, same inode | Explicit recovery |
| Legacy binding | Other legacy device or volume registration, same inode | Explicit recovery |
| Confirmed legacy binding | Exact confirmed volume and inode | Continue |
| Any | Different inode or volume UUID, invalid root or identity | Refuse |

Remove `matches_pair` authorization and any startup-volume device tolerance in live project authorization that could bypass confirmation. Do not change comparison helpers used for independent storage identities (`connected_opencode/source.rs::storage_matches`, `cbm_service.rs::same_store`).

## Persistence

Additive table in the schema-18 store; schema version and binding shapes unchanged.

```sql
CREATE TABLE IF NOT EXISTS project_reconnections (
    project TEXT NOT NULL,
    root TEXT NOT NULL,
    legacy_identity TEXT NOT NULL,
    current_identity TEXT NOT NULL,
    confirmed_ms INTEGER NOT NULL,
    PRIMARY KEY (project, root, legacy_identity)
);
```

`current_identity` is `volume:<uuid>:<inode>`, `legacy_identity` is `device:inode`, same inode. Candidates come only from durable sessions and accepted historical registrations, never from the client. `previous_project_bindings` stays for integrity and grants no authority.

Selection transaction: canonicalize and open no-follow; identify from that descriptor; read registration and eligible bindings before the current early return; check active work and the client decision; in one transaction keep previous registrations, update the registration, delete obsolete confirmations, apply trust, insert confirmations; recheck path and descriptor before commit; only then refresh navigation, notify the scheduler and update Codebase Memory.

Downgrade: builds before PR #47 ignore the table, so database triggers on the registration table invalidate confirmations when any binary changes a registration (update, upsert or replace); trust-only writes keep them. Triggers cannot change an older binary's own startup-volume device leniency. The permissive PR #47 build must not ship or be a rollback target.

## Consumers

- Startup inspection and load: accept current or recorded historical bindings structurally, without requiring a mounted folder.
- `session_project` / `execution_project`: resolve through exact equality or a persisted confirmation, return the immutable session binding, and validate the live folder against the current registration. Changing only `same_binding` is insufficient because `execution_project` revalidates the historical binding.
- `save_session`: stored identity immutable; confirmed sessions can save; disconnected history stays readable.
- Admission and snapshots (`lib.rs`, `configuration.rs`, `ordinary.rs`, `session_tasks/admission.rs`): keep the original binding.
- Queue and dispatch: skip sessions awaiting reconnection in `claim_next_with_limit`; recheck before native dispatch; never a global persistence failure.
- Grants and decisions: original binding stays in actor scopes and provenance digests; require live confirmed authority to use grants; keep revocation behavior.
- File access (`images.rs`, `git_review.rs`, `review_panel.rs`, `session_mcp/inspection.rs`, `external_path.rs`): validate opened roots against the live registration.
- Discovery, history adoption, migration and tools cannot create confirmations.

## API

`POST /api/projects`, existing guards. When a decision is needed, HTTP 409 with the existing problem fields, code `project_reconnection_required` and `reconnection: {root, conversationCount, challenge}`, with no side effects. The second request adds `reconnection: {choice: "reconnect" | "add_only", challenge}`; cancel sends nothing. The challenge is a digest over canonical root, registration, live identity, sorted eligible session IDs and bindings, and trust choice, recomputed under the store lock; mismatch returns `project_reconnection_stale`. It does not replace authentication. Older clients receive a safe conflict.

## Web

Second step in the existing Add project dialog (`frontend/src/sidebar.tsx`):

- Title: "Reconnect older conversations?"
- Body: "Deck found N older conversations for this folder. It can't verify that this is the same disk they used before. Reconnect only if you recognize this folder. Older conversations may use their saved runner context and permissions." Singular wording for one; show the canonical path.
- Actions: "Reconnect conversations", "Add without reconnecting", "Cancel".
- Trust stays independent; reconnect is not the default keyboard action; Escape, focus restoration, announced errors and retry without losing input.
- Disconnected conversation: "To continue this conversation, choose Add project and select its original folder again."

Never prompt on startup, navigation or client reconnect.

## Risks and defaults

The user can confirm a wrong folder, so path, count and consequences are disclosed. A cloned volume with duplicated UUID and inode is indistinguishable. Volume roots and volumes without a UUID are ineligible. Exact legacy bindings keep working until a mismatch is observed.
