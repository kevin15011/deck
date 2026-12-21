## ADDED Requirements

### Requirement: Trusted standalone defaults
A standalone Deck host SHALL discover signed releases using the official target-specific endpoint and reviewed public key when no update configuration is supplied. The default SHALL NOT extend to embedded consumers.

#### Scenario: Local build without configuration
- **WHEN** a standalone source build starts with no explicit key or URL
- **THEN** it can check for a newer stable version without opening settings
- **AND** it requires explicit download and activation actions before replacing an executable

#### Scenario: An embedded host does not configure updates
- **WHEN** the library updater is opened without explicit settings
- **THEN** it does not initiate official update requests

### Requirement: Explicit configuration
Deck SHALL honor runtime settings before build settings for each field and SHALL NOT silently substitute official trust material for an explicit configuration.

#### Scenario: A publisher supplies a key
- **WHEN** an operator configures a valid public key
- **THEN** it takes precedence over the default and uses the configured feed or the official endpoint if omitted

#### Scenario: Missing or invalid trust configuration
- **WHEN** a custom URL lacks an explicit key or a supplied setting is invalid
- **THEN** Deck does not check using a fallback key or alternate endpoint

#### Scenario: Offline operation
- **WHEN** the process starts with DECK_UPDATE_DISABLED=1
- **THEN** background and manual checks make no requests even with valid feed settings

### Requirement: Signed installation
Deck SHALL preserve signature, digest, platform, channel, compatibility and version checks and the existing restart and rollback gates.

#### Scenario: Untrusted or stale candidate
- **WHEN** a manifest cannot be authenticated by the current key, an artifact differs from its signed digest or a release is not newer
- **THEN** it cannot be installed as a new update
