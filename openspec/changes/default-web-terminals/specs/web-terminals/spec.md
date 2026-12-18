## ADDED Requirements

### Requirement: Default terminal availability
Deck SHALL enable Web Terminal when the host has a valid state directory and no terminal preference. Deck SHALL preserve an explicit choice across restart.

#### Scenario: First use or upgrade
- **GIVEN** a host with no terminal configuration file
- **WHEN** an authenticated local browser or eligible paired browser through verified Tailscale Serve requests a terminal
- **THEN** the user can open one without a settings change or activation prompt
- **AND** loading the default creates neither a shell nor a preference file

#### Scenario: Local operator disables terminals
- **WHEN** the local operator saves the disabled preference and restarts Deck
- **THEN** terminals stay disabled until the operator enables them
- **AND** disabling with foreground work still requires confirmation

### Requirement: Terminal access boundaries
Deck SHALL keep terminal authorization independent of the availability default.

#### Scenario: Unavailable or invalid state
- **WHEN** the state directory is unavailable or an existing preference cannot be read or parsed
- **THEN** Deck keeps terminals unavailable

#### Scenario: Remote access
- **WHEN** a caller lacks valid authorization or uses Funnel
- **THEN** terminal access is denied
- **AND** remote callers cannot manage the setting and revocation ends attached access
