## ADDED Requirements

### Requirement: Apply the admitted member policy
Deck SHALL apply the effective permission policy to fresh and resumed Antigravity member requests.

#### Scenario: Ordinary authorized action
- **WHEN** an active member in a trusted project requests an eligible harmless action under YOLO
- **THEN** the action proceeds without a user decision

#### Scenario: Confirmation required
- **WHEN** Ask first requires review or an action requires explicit confirmation in any mode
- **THEN** the member cannot perform the action automatically

#### Scenario: Changed policy
- **WHEN** an attempt is admitted following a policy change
- **THEN** only applicable current authority governs subsequent requests
