## ADDED Requirements

### Requirement: Apply the effective permission policy
Both Claude roles SHALL respect the current admitted policy without discarding safeguards.

#### Scenario: Eligible action
- **WHEN** a trusted Lead or member asks for an eligible non-destructive operation under YOLO in a fresh or resumed session
- **THEN** Deck permits the operation without a user decision

#### Scenario: Review required
- **WHEN** Ask first requires review or a mandatory confirmation applies in any mode
- **THEN** the request cannot proceed automatically

#### Scenario: Mode transition
- **WHEN** the user changes approval mode
- **THEN** the next applicable request follows its valid contract and stale authority never broadens access
