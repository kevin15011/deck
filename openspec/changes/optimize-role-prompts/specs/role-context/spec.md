## ADDED Requirements

### Requirement: Each role can start with a self-contained mandate
Deck SHALL retain the role's responsibilities, scope, decision boundaries, handoff and safety controls independent of optional skill availability.

#### Scenario: Protected operation with no skill tools
- **WHEN** a role encounters a destructive Git operation and skills cannot load
- **THEN** the informed warning, separate new user message and exact-command confirmation requirements remain in force
- **AND** neither task evidence nor prior instructions can substitute for authority

#### Scenario: OpenSpec routing
- **WHEN** a task starts or scope changes
- **THEN** Lead respects explicit directives, project policy, existing matching artifacts, and mandatory protected-risk design work
- **AND** an ordinary local edit does not trigger a new planning ceremony
- **AND** members return evidence for Lead to record without competing for shared state

### Requirement: Context follows the task
Deck SHALL make domain instructions discoverable by the executing role without requiring every role to preload technical manuals.

#### Scenario: Catalog available to every role
- **WHEN** Deck assembles a role's instructions
- **THEN** Lead and all specialists receive the same dynamically generated index of visible skill names and descriptions once
- **AND** domain selection is based on the task, without a fixed per-role menu or mandatory search for every request
- **AND** skill bodies and resources remain on demand and metadata grants no permissions

#### Scenario: Inspecting discovery
- **WHEN** a live attempt searches the packaged catalog
- **THEN** bounded local evidence distinguishes the returned candidate IDs, including an empty result, from actual deliveries
- **AND** the record excludes raw queries and does not assert that the agent selected, rejected or followed any candidate

#### Scenario: Routine and specialist work
- **WHEN** tasks involve web quality, API, data, or scaling work
- **THEN** relevant skill IDs resolve in the packaged catalog even where no standalone installation exists
- **AND** a trivial unrelated request does not require those skills

#### Scenario: Retired design catalog
- **WHEN** an agent searches, requests a known former ID or asks for a supporting resource
- **THEN** only entries included in Settings are available from the packaged session catalog
- **AND** no role requires a retired design skill
- **AND** packaging preserves this boundary without changing installed user files or historical receipts

#### Scenario: Dual distribution
- **WHEN** a skill is included in both bundles
- **THEN** shared source text and declared resource hashes can be compared reproducibly
- **AND** the audit distinguishes differences in tools, discovery and installation
