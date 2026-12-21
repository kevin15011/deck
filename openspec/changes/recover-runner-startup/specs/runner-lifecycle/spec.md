## ADDED Requirements

### Requirement: Connected Codex delivery is independent of MCP readiness
Deck SHALL dispatch connected Codex messages without MCP status requests, checks for server availability or isolation retries.

#### Scenario: Startup, resume, retained or member turn
- **WHEN** MCP discovery hangs, fails, returns ambiguous tools or never starts
- **THEN** an otherwise authorized message is sent exactly once with unchanged configuration
- **AND** the runner receives the assigned role, trust and tool restrictions

#### Scenario: An actual operation requests authority
- **WHEN** a tool requests approval
- **THEN** Deck checks the session binding or external source and enforces the effective role and consent
- **AND** unavailable evidence cannot authorize the operation or attest a runtime inventory

### Requirement: Recover incomplete usage checks without changing billing authority
Deck SHALL automatically refresh transient usage evidence before the first send and on reuse without multiplying retries across layers.

#### Scenario: Fresh evidence recovers
- **WHEN** incomplete data is followed by a matching subscription with available included usage and verified disabled credits
- **THEN** the same preparation releases one send

#### Scenario: No usable proof
- **WHEN** the usage response remains inconclusive or explicitly reports a plan mismatch, paid credits enabled or an exhausted limit
- **THEN** Deck sends no input and identifies the specific failure without exposing account details

### Requirement: Preserve continuity
Both runners SHALL respect cancellation, existing dispatch fences and session ownership throughout recovery.

#### Scenario: Interrupted preparation
- **WHEN** work is canceled or an earlier send may already have occurred
- **THEN** recovery sends no duplicate and does not consume an unrelated queued message

### Requirement: Avoid MCP status dependencies on every connected runner
Connected runners SHALL keep endpoint ownership checks and avoid service health probes before input.

#### Scenario: Native status unavailable
- **WHEN** the SDK or HTTP status service is unavailable but the runner is authorized to receive input
- **THEN** an ordinary message reaches the runner without a status call or an inventory-driven restart
- **AND** no role, billing or consent check is relaxed
