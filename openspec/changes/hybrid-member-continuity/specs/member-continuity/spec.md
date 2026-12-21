## MODIFIED Requirements

### Requirement: Local corrections SHALL use compatible context within the measured budget

#### Scenario: An older integrated implementation needs a correction
- **WHEN** the Lead continues the same task with the same compatible owner and headroom
- **THEN** prefer native context even beyond five minutes and 80,000 tokens

#### Scenario: Independent work or uncertain evidence
- **WHEN** an assignment is new, review-only, explicitly fresh, incompatible, over budget or lacks required continuity evidence
- **THEN** create a fresh bounded handoff for automatic selection
- **AND** never replay after an ambiguous provider result
