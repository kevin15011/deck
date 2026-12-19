## ADDED Requirements

### Requirement: Explicit new session trust
Deck SHALL prompt for the target folder only when untrusted.

#### Scenario: Accept, decline or cancel
- **WHEN** creating a session in an untrusted folder
- **THEN** an explicit grant saves against that binding before creation, declining keeps restrictions and cancelling has no side effect
- **AND** failed saves preserve the draft for recovery and cannot silently grant access

#### Scenario: Trusted or existing session
- **WHEN** opening a trusted project or editing assignments
- **THEN** Deck does not prompt for trust

### Requirement: Built-in workspace features
Deck SHALL keep terminal and web preview availability independent of user preferences.

#### Scenario: Upgraded host
- **WHEN** a valid host has disabled terminals in its old configuration
- **THEN** eligible users can open terminals, without a settings switch
- **AND** unauthenticated, revoked or ineligible callers cannot access them
- **AND** no shell starts and no port is published automatically

### Requirement: Discoverable maintenance
Deck SHALL expose safe maintenance in active settings.

#### Scenario: Runner installation
- **WHEN** the user checks runner updates
- **THEN** each supported target shows the applicable update, manual handoff or reason it is unavailable
- **AND** a stale identity or busy installation cannot bypass coordination

#### Scenario: CLI missing with a runner plugin
- **WHEN** a runner integration exists without a Context Mode executable
- **THEN** a separate official CLI install is available and requires an explicit action
- **AND** installation leaves the runner configuration and other installations untouched

#### Scenario: Codebase Memory update
- **WHEN** the official installer fails or the expected version cannot be confirmed
- **THEN** a bounded actionable error identifies the stage without revealing process output
- **AND** successful updates are checked at the intended path

#### Scenario: Damaged legacy terminal preference on the 2.4.0 host
- **WHEN** terminal access fails because the legacy preference cannot be read
- **THEN** only the authorized local host can explicitly repair it from Terminals
- **AND** repair replaces a dangling link without following it, restores normal availability, and never offers a toggle or force-closes work
- **AND** healthy hosts, remote callers and unrelated errors do not expose repair
