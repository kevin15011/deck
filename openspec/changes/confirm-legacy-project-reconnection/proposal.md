# Confirm legacy conversations when adding a project again

## Why

Older macOS installations recorded project folders as device number plus inode. Device numbers can change after a restart. A volume UUID learned today cannot establish which volume held an earlier conversation. Accepting a matching inode automatically can hand conversations, native runner context and permissions to another folder; refusing every mixed identity strands legitimate conversations.

## What changes

- Explicitly adding a folder asks the user whether to reconnect eligible older conversations, also when an earlier re-add already registered the folder.
- The confirmation is persisted for the exact recorded binding and current folder identity.
- Session identities, admission snapshots, native provenance and grant scopes stay unchanged.
- Disconnected conversations and queued messages stay recoverable without blocking other projects.
- The automatic acceptance of mixed bindings introduced in PR #47 is removed.

## Out of scope

Migrating native histories, granting project trust, changing runner storage identity, and moving conversations between projects.

## Delivery

In PR #47, before it merges.
