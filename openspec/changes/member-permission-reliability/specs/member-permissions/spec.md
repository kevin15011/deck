## ADDED Requirements

### Requirement: Trusted delegated inspection
Deck SHALL provide read-only project inspection to trusted members through the authenticated session bridge.

#### Scenario: Read, list or search
- **WHEN** an active member requests a supported inspection of a local project file or directory
- **THEN** the result is bounded and returned without an extra user decision
- **AND** writes, traversal, protected targets, links, expired authority and untrusted roots are rejected

### Requirement: Native authorization compatibility
Deck SHALL preserve role and project authority while accepting valid native file operations.

#### Scenario: Native write and shell review
- **WHEN** a trusted writable member edits one normal project file or submits a reviewable command with a long project path
- **THEN** the edit can proceed and the command can reach the existing permission policy
- **AND** a conflicting target, read-only write, untrusted escalation or secret cannot pass

### Requirement: Honest outcomes
Deck SHALL distinguish an unavailable report from successful completion.

#### Scenario: Empty or denied response
- **WHEN** a provider stops with no useful report
- **THEN** no blank successful result is reported or replayed
- **AND** denial categories exclude raw commands, paths, credentials and provider output

### Requirement: Avoid false denials for equivalent local requests
Deck SHALL recognize equivalent project file spellings and preserve the approval boundary for native execution.

#### Scenario: Trusted inspection
- **WHEN** a live member supplies an absolute project path or a leading dot slash
- **THEN** the same pinned traversal and protected-target checks apply as for a relative path

#### Scenario: Native shell input
- **WHEN** a trusted Apply role submits an unambiguous shell command
- **THEN** dispatch it through the applicable review policy without treating descriptive metadata as authority
- **AND** report specific categories for unsupported arguments, conflicting data, unsafe directories and unavailable decisions without logging user data

#### Scenario: Trusted Git inspection
- **WHEN** a trusted member needs current worktree status
- **THEN** the same confined Git inspection is available across all four adapters subject to native restrictions and live assignment authority

### Requirement: The assigned role alone SHALL NOT disable Bash for a trusted project

#### Scenario: Trusted investigation, architecture, review or implementation
- **WHEN** the member submits a valid foreground shell request
- **THEN** the native sandbox or the applicable permission flow handles the command
- **AND** a shell request does not itself grant native editing tools, trust, or reusable authority

#### Scenario: A conflicting or denied request
- **WHEN** a user declines a command or the request conflicts with native policy, authorization or actual command identity
- **THEN** Deck withholds that operation and accepts subsequent authorized requests while the provider remains active
- **AND** a provider ending without a report is never treated as successful completion

### Requirement: Ordinary native Bash commands SHALL survive ACP representation changes

#### Scenario: Metadata varies across native copies
- **WHEN** Antigravity provides an exact native Bash command and unambiguous project directory with additional display fields or equivalent argument aliases
- **THEN** Deck passes the actual command to the configured shell flow regardless of the member role
- **AND** no ancillary field can substitute a different command or grant approval

#### Scenario: Missing or inconsistent action
- **WHEN** native copies disagree, lack an executable command, or carry unsupported execution inputs
- **THEN** Deck distinguishes the failure categories without recording arguments or exposing private paths

#### Scenario: Compound project inspection with a long tool ID
- **WHEN** a trusted member submits a local project path adjacent to a shell separator with a valid 200-byte native tool ID
- **THEN** the original command and identity reach review intact and following sensitive arguments remain protected

## Session YOLO follow-up

### Requirement: YOLO SHALL honor the session decision for ordinary trusted member shell commands

#### Scenario: A trusted member inspects the project in YOLO
- **WHEN** a live trusted member requests an ordinary authorized Bash command under YOLO
- **THEN** Deck applies the admission decision without a second prompt or reusable grant, including on macOS
- **AND** Ask first, revoked authority, explicit provider denials and protected Git operations retain their existing boundaries

## Private shell authorization in YOLO

### Requirement: Private YOLO authorization SHALL be separate from display

#### Scenario: An investigation searches for a long source identifier
- **WHEN** an authorized trusted YOLO member uses a command with a token-shaped search term
- **THEN** the host grants only that invocation without publishing command arguments or creating a prompt
- **AND** conflicting commands, revoked authority, internal bearer references, scope overrides and protected Git retain their safeguards
- **AND** review mode still withholds sensitive arguments

### Requirement: ACP command options SHALL follow session consent

- **WHEN** a trusted, live member requests an otherwise authorized command with IsDaemon or BypassSandbox
- **THEN** YOLO may authorize this invocation once, and Ask first presents the options for one-shot consent
- **AND** neither option creates a reusable grant, changes global settings, suppresses protected Git review or overrides a runner denial
- **AND** contradictory copies and invalid types remain invalid. Unflagged commands retain their existing behavior.
