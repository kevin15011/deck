## ADDED Requirements

### Requirement: Single managed owner
Deck SHALL preserve one serving owner per state directory and a stable service parent across managed updates.

#### Scenario: Concurrent startup
- **WHEN** login and manual launch race for the same state
- **THEN** exactly one host serves and the losing launcher leaves the owner intact

#### Scenario: Consecutive updates
- **WHEN** a managed host restarts and activates two compatible signed updates
- **THEN** the manager retains one parent and each accepted host reports a fresh boot identity
- **AND** unrelated processes inherit no lifecycle endpoint

### Requirement: Safe activation
Deck SHALL preserve explicit activation, readiness checks and transaction evidence across interruption.

#### Scenario: Active work or deferred activation
- **WHEN** work remains busy or uncertain or the user selected Later
- **THEN** Deck retains the staged update and permits drafting and queueing

#### Scenario: Interrupted handoff
- **WHEN** activation fails before commitment or commitment cannot be established
- **THEN** Deck restores a verified previous binary only on proven noncommit
- **AND** ambiguous outcomes preserve evidence and display recovery guidance without dispatching work

#### Scenario: Recovered queue
- **WHEN** an interrupted attempt stops and ownership settles during normal operation or after restart
- **THEN** Deck admits the next eligible queued message once and preserves context, partial responses and decisions without replaying the interrupted attempt

### Requirement: User control
Deck SHALL respect intentional stop and registration preferences across updates.

#### Scenario: Stop during handoff
- **WHEN** a stop arrives during activation
- **THEN** the settled host drains and the parent exits without relaunching before the next login

#### Scenario: Opt-out and removal
- **WHEN** a user disables startup and later updates or uninstalls
- **THEN** updates preserve opt-out and uninstall removes only Deck-owned registration while preserving user data
