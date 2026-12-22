## ADDED Requirements

### Requirement: Version and discovery
Deck SHALL support OpenCode 2.x exclusively and report readiness and available models accurately.

#### Scenario: Unsupported installation
- **WHEN** the installed executable reports 1.x
- **THEN** Deck explains the 2.x requirement and upgrade path before launching a session

#### Scenario: Model discovery
- **WHEN** a 2.x CLI lists provider/model identifiers
- **THEN** Deck offers valid selections without the removed verbose flag

### Requirement: Scoped execution
Deck SHALL preserve the same approval, cancellation, streaming and recovery guarantees for both roles.

#### Scenario: Interrupted owner
- **WHEN** a connection or daemon restarts with an interrupted prompt and queued work
- **THEN** preserve history and uncertain outcomes, do not replay the interrupted prompt and dispatch the next item once after settlement

#### Scenario: Delegation
- **WHEN** a member requests a tool or returns a result during an initial task or follow-up
- **THEN** bind each decision and result to the authorized attempt, reject stale events and enforce mandatory confirmations
