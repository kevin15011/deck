# Signed updates for locally built Deck

## Why

Replacing an official executable with a normal local build removes its publisher key. That disables discovery of signed releases until a key is provisioned again. The existing self-update working brief still governs restart, rollback and session continuity.

## What changes

Provide the verified official Ed25519 public key as the default for the standalone Deck host. Keep explicit configuration, embedded hosts and manual installation independent. Give offline operators and fixtures a process-level opt-out. Keep existing update state and the signed release protocol intact.

## Impact

A default locally built host periodically contacts the official GitHub release endpoint. A successful check may advertise a newer stable release. Only a deliberate installation can replace a development executable. No signing secret, additional trust service, state migration or change to user permissions is involved.
