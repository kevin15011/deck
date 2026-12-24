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

### Requirement: Reusable shell command consent
Deck SHALL offer bounded session approval to the connected OpenCode Lead and eligible members and enforce the scope it shows.

#### Scenario: Arguments change
- **WHEN** a user grants a command family and the same actor requests an eligible use with different literal arguments
- **THEN** reuse the delivered approval without another card and reply only for that invocation
- **AND** a different tool, new execution effect, or unapproved pipeline segment requires separate authority

#### Scenario: Isolation and revocation
- **WHEN** authority is absent, stale, revoked, cancelled, denied, protected or belongs to another actor
- **THEN** no reusable approval can release the action
- **AND** historical consent cannot acquire broader meaning on upgrade

#### Scenario: Concurrent requests and restart
- **WHEN** consent becomes delivered while a matching request is pending, or a compatible session is reopened
- **THEN** reconsider eligible requests without replaying previous calls or overwriting user responses

#### Scenario: Review card
- **WHEN** a supported shell request needs user approval
- **THEN** show the command, working directory and scope, prefer the named families over a blanket grant and submit only the selected opaque ID

### Requirement: Effect-based relay tiers
Deck SHALL classify OpenCode relay shell requests through one effect-based policy with `policy_revision: 2` isolation and honest provenance.

#### Scenario: Bounded inspection
- **WHEN** a trusted session requests a verified read-only inspection shell command (including bounded project globs and grep filters) with no explicit native `ask` or `deny`
- **THEN** allow it automatically with `Intrinsic` provenance, no review card, and no reusable grant identity

#### Scenario: Additive capability consent
- **WHEN** a qualified command uses non-intrinsic capabilities such as `git.inspect` (or `cargo.*` / `bun.*` for writable roles)
- **THEN** offer only the missing named capabilities alongside exact consent, isolate grants by role, and disclose possible Git helper configuration on `git.inspect`
- **AND** never widen revision-1 historical grants into revision-2 capability consent

#### Scenario: Explicit native ask precedence
- **WHEN** an explicit native `ask` rule matches a request
- **THEN** require fresh review without creating or consuming reusable session grants
