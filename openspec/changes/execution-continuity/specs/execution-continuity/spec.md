# Execution continuity

## ADDED Requirements

### Requirement: Isolate local failures
Deck SHALL retain authorized work and all accepted output through recoverable reader congestion and technical Lead failure.

#### Scenario: Three running and four waiting
- **WHEN** the Lead loses its transport without cancellation
- **THEN** the seven independent admissions retain their scope and current decisions
- **AND** a revoked scope cannot dispatch or release an operation

#### Scenario: Explicit stop
- **WHEN** the user explicitly cancels the same root
- **THEN** all and only its descendants stop with the source recorded and occupied capacity remains reserved until settlement

#### Scenario: Burst and closure
- **WHEN** a route stalls around 255, 256, 257 or thousands of frames
- **THEN** siblings make progress and retained events drain in order before the original terminal cause
- **AND** finite resource exhaustion is explicit and cannot authorize a request

### Requirement: Protect event and launch identity
Deck SHALL enforce method-specific correlation and maintain immediate security revocations across runners.

#### Scenario: Informational and critical identities
- **WHEN** the protocol permits an unscoped informational event
- **THEN** it cannot terminate a valid turn or mutate another turn
- **AND** missing, malformed or foreign authority on attributed effects cannot pass validation

#### Scenario: Preferences and revocation
- **WHEN** a user changes a future model preference or replaces an optional package
- **THEN** valid active execution continues while stale reuse is prevented
- **AND** security changes remain enforceable immediately

### Requirement: Recover without replay
Deck SHALL preserve history, decisions, partial output, queued requests and member results across restart.

#### Scenario: Uncertain delivery
- **WHEN** the prior process is confirmed stopped
- **THEN** the next eligible input runs once in the original session and no interrupted input is resent
