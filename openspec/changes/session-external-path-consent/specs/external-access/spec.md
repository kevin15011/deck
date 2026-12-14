# Session external access

## MODIFIED Requirements

### Requirement: Location alone does not block a native file operation
Deck SHALL apply the same role and operation rules to eligible native file requests in trusted projects regardless of location. Deck SHALL NOT require approval, a prior grant, or a workspace registration solely because a target is outside the project root.

#### Scenario: Deck-wide applicability
- **WHEN** a Lead or any eligible subagent accesses a sibling worktree or unrelated folder through a supported runner
- **THEN** every Deck-controlled file boundary applies the same location rule regardless of runner or role
- **AND** a runner-specific restriction must be distinguished from a Deck-selected configuration or permission gate
- **AND** independent role and operation limits continue to apply

#### Scenario: Review another worktree
- **WHEN** Quality requests a valid file or folder in another worktree or independent project
- **THEN** its allowed read operations receive a successful native response without a location prompt
- **AND** a write by Quality remains disallowed

#### Scenario: An eligible implementation agent uses an external file
- **WHEN** an implementation agent requests an otherwise authorized file operation outside the project
- **THEN** the ordinary operation policy applies without an additional location gate
- **AND** untrusted, malformed, stale and protected requests remain restricted

#### Scenario: Reopen a session created under the previous policy
- **WHEN** the host loads a previous external consent record
- **THEN** history is preserved and no old request is replayed or converted into general authority
- **AND** new operations are independent of the earlier consent

## Historical requirements superseded by the location rule above

## ADDED Requirements

### Requirement: Ask at the first external operation
Deck SHALL present an actionable permission request with the requesting actor, operation, target type, complete safe path and session duration when the project boundary alone prevents a recognized, otherwise eligible file or directory operation. A positive session decision covers only the requested scope. The user SHALL be able to deny the request.

#### Scenario: A reviewer needs a file outside the project
- **WHEN** a read-only member requests an existing external file without a matching grant
- **THEN** the existing decision surface offers session access for that file
- **AND** after approval the original live request can continue once without a new turn
- **AND** reading it again in the same session needs no additional approval
- **AND** a sibling file, the parent directory and a write are not covered

#### Scenario: An external directory contains a worktree
- **WHEN** the user approves a directory for a session
- **THEN** eligible operations of the approved class on that directory or its descendants can reuse the grant after reopening Deck
- **AND** a similarly named directory, a symlink escape and another session cannot reuse it
- **AND** a file operation never silently requests a grant for a whole parent folder

### Requirement: Keep existing authority boundaries
Deck SHALL check current trust, session, target identity, actor eligibility and native request identity before releasing access. The external grant supplies only the missing path scope.

#### Scenario: A different agent needs access
- **WHEN** a second eligible agent in the session requests the same approved path and operation
- **THEN** Deck reuses the grant without broadening the second agent's role
- **AND** shell, protected actions and writes by read-only roles remain outside the grant

#### Scenario: Unsafe or revoked request
- **WHEN** the target cannot be established, input fields disagree, identity changes during approval, project trust is removed, or the owning request expires or is cancelled
- **THEN** Deck withholds permission and stale responses cannot authorize the operation
- **AND** restoring trust does not resurrect a revoked grant
- **AND** ordinary missing project paths do not cause unrelated external grants

### Requirement: Preserve progress
Deck SHALL avoid duplicate simultaneous approval cards for equivalent requests and preserve unrelated work.

#### Scenario: Multiple reads and a denial
- **WHEN** the same eligible request arrives concurrently and the user declines
- **THEN** no grant is saved and each live request receives at most one terminal answer
- **AND** the caller can continue with other work and report any limits
- **AND** an interrupted request is not replayed on restart
