## ADDED Requirements

### Requirement: Explicit legacy reconnection

Deck SHALL require an explicit decision before reconnecting a conversation whose recorded legacy identity differs from the current registration or whose recorded device number no longer matches the folder.

#### Scenario: Differing identity on any volume
- **GIVEN** a legacy `device:inode` session and a folder with the same root and inode under a volume UUID registration or another device number
- **WHEN** Deck loads, restarts, selects or discovers the project
- **THEN** the conversation is preserved and cannot execute, and explicit Add project offers reconnection

#### Scenario: Confirmed reconnection survives restarts
- **WHEN** the user confirms and the folder keeps root, volume UUID and inode across restarts and device renumbering
- **THEN** the eligible conversations continue without another prompt

#### Scenario: Exact identity
- **WHEN** session, registration and live folder identities match exactly and that binding was never superseded
- **THEN** operation continues without a prompt

#### Scenario: Reused superseded identity
- **WHEN** a folder reports the exact device and inode of a binding that another registration superseded
- **THEN** the old conversations do not regain authority without confirmation, and without a volume UUID they stay disconnected

### Requirement: Bounded eligibility

Deck SHALL offer reconnection only to recorded legacy bindings with the same project ID and canonical root, the same live inode and a verifiable current volume UUID.

#### Scenario: Ineligible folder
- **WHEN** the inode differs, the identity is malformed, the root is unavailable or noncanonical, the folder is a volume root (inode 2), the volume has no UUID, or the session records a different volume UUID
- **THEN** legacy reconnection is refused

### Requirement: Durable and bounded confirmation

Confirmation SHALL apply only to the exact legacy binding and current volume binding it was given for.

#### Scenario: Replacement after confirmation
- **WHEN** a replacement folder (other root, UUID or inode) is registered
- **THEN** earlier confirmations are invalidated and do not return with the old disk

#### Scenario: Stale decision or failed write
- **WHEN** the folder, registration or eligible conversations change between prompt and submission, or persistence fails
- **THEN** nothing is applied, including trust

### Requirement: Independent user decisions

#### Scenario: Reconnect, add only, cancel
- **WHEN** the user picks "Reconnect conversations"
- **THEN** exactly the disclosed bindings are reconnected, and trust and permissions keep their existing rules
- **WHEN** the user picks "Add without reconnecting"
- **THEN** the folder is usable for new conversations, older ones stay preserved and a later Add project offers recovery again
- **WHEN** the user cancels
- **THEN** registration, trust, confirmations, history and queue are unchanged

### Requirement: Consistent session authority

The same decision SHALL govern save, admission, dispatch, task execution, grants and project file access. Disconnected history stays inspectable. Confirmation does not override OpenCode storage, native provenance or code map validation.

### Requirement: Queue continuity

#### Scenario: Queued message awaiting confirmation
- **THEN** it is retained with an explanation of how to reconnect, and work for other projects continues

#### Scenario: After confirmation
- **THEN** it becomes eligible exactly once, with the daemon running or after a restart; no interrupted turn is replayed
