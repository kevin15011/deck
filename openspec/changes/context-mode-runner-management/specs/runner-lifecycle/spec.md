## ADDED Requirements

### Requirement: Separate lifecycle observations
Deck SHALL distinguish desired state, package source and version, declared configuration, effective registration, loaded version and operational evidence for every supported runner. Unknown evidence SHALL remain unknown.

#### Scenario: Installed package with broken registration
- **WHEN** the plugin directory exists but MCP initialization or expected tool discovery fails
- **THEN** Settings reports the failing capability and recovery action and withholds an operational verdict

#### Scenario: Unsupported capability
- **WHEN** the runner cannot expose a hook or report its loaded version
- **THEN** Deck distinguishes unsupported or unverified behavior from a successful check

### Requirement: Reconcile local drift
Deck SHALL detect registration, package, executable, and hook changes at startup, on relevant external changes, after lifecycle actions, before new executions and following initialization failure. Unchanged turns SHALL avoid package network requests and repeated heavyweight probes.

#### Scenario: First repair of an independent Codex registration
- **GIVEN** an enabled Codex plugin, one stale direct MCP entry and four obsolete hook commands pointing into a deleted bundle, without proof of ownership
- **WHEN** Deck starts, detects drift or receives Refresh
- **THEN** Deck leaves both files unchanged and offers an explicit Repair
- **WHEN** the user confirms Repair and the registration still matches the safe migration criteria
- **THEN** Deck migrates the registration while preserving policy and independent plugin ownership

#### Scenario: Plugin replaces a deleted release
- **GIVEN** a Codex registration already managed by Deck with its fingerprint intact
- **WHEN** the next release becomes available through the marketplace
- **THEN** Deck resolves the current plugin without pinning another release, checks hook trust and avoids duplicate effective registrations
- **AND** any ambiguous custom entries remain intact with a visible conflict

#### Scenario: Repair converges
- **WHEN** two processes reconcile the same installation during a partial update
- **THEN** neither overwrites intervening user edits or accepts a partial installation
- **AND** retry after completion converges without repeated writes

### Requirement: Respect lifecycle ownership
Deck SHALL distinguish passive inspection, local Refresh, explicit Repair, targeted Update, Install, disable, enable and Uninstall. Mutating operations SHALL enforce existing authority checks. Deck SHALL preserve unrelated entries, independent packages, credentials, trust decisions and user data.

#### Scenario: Uninstall after user customization
- **WHEN** a previously managed entry has changed ownership or content
- **THEN** Deck removes only demonstrably owned artifacts and identifies any conflict

#### Scenario: Failed multi-file change
- **WHEN** an operation fails after a partial write or the daemon restarts mid-operation
- **THEN** Deck can restore or safely resume the owned change without overwriting concurrent edits

### Requirement: Preserve active sessions
Deck SHALL distinguish changes to optional tooling from changes that invalidate execution authority. Deck SHALL preserve event identity checks and retire obsolete reusable runtimes safely.

#### Scenario: Active Lead and multiple members
- **WHEN** tooling changes while a Lead and members are active with a queued message
- **THEN** an optional upgrade alone does not revoke valid work, an obsolete runtime is not silently reused, and a foreign event is still rejected
- **AND** the next message runs once when ownership settles, including after restart, without replaying an interrupted turn

#### Scenario: Offline operation
- **WHEN** the local installation works and the registry is unavailable
- **THEN** eligible local use continues and update availability reflects missing evidence
