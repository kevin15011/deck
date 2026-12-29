# Deck Forge integration

## ADDED Requirements

### Requirement: Host profile revisions (FI-01)
Deck SHALL store the profiles used by Forge on the host as immutable revisions.

#### Scenario: Save a browser profile
- **WHEN** a user saves an existing browser profile to the host
- **THEN** the host stores every assignment with inherited defaults resolved
- **AND** the browser profile is unchanged

#### Scenario: Edit a profile
- **GIVEN** work pinned to revision 1
- **WHEN** the user saves changes to that profile
- **THEN** revision 2 is created and revision 1 still resolves to its original assignments

#### Scenario: Competing edits
- **WHEN** an edit names a revision that is no longer current
- **THEN** it fails and nothing changes

#### Scenario: Unavailable model
- **WHEN** a stored assignment's model is unavailable
- **THEN** the profile is reported as unavailable and no other model is substituted

#### Scenario: Availability not known yet
- **WHEN** no recent runner discovery exists for the project
- **THEN** the profile is reported as unavailable while discovery refreshes in the background

#### Scenario: Unresolved role
- **WHEN** a role has no explicit assignment, no host default and no inheritance rule for the lead's runner
- **THEN** the save fails and nothing is stored

#### Scenario: Defaults change later
- **WHEN** host or project defaults change after a revision is stored
- **THEN** that revision keeps its assignments

### Requirement: Private channel (FI-02)
Deck SHALL communicate with Forge only through an authenticated private channel to a verified child process that it owns.

#### Scenario: No credential disclosure
- **WHEN** Forge runs, fails or is cancelled
- **THEN** no administrator credential reaches it, and the capability appears in no argument, environment, log, stored state or error

#### Scenario: Invalid traffic
- **WHEN** a message is malformed, oversized, repeated, out of scope or incompatible
- **THEN** it has no effect

#### Scenario: Cancellation
- **WHEN** Deck cancels a stalled call
- **THEN** the process and its descendants end, and an unanswered change stays unknown

#### Scenario: Forge is unavailable
- **WHEN** Forge is missing, unverified, incompatible or crashes
- **THEN** ordinary sessions keep working

### Requirement: Worktree binding (FI-03)
Deck SHALL create at most one visible session per Forge creation key, bound to one validated worktree.

#### Scenario: Lost reply
- **WHEN** the same creation is repeated after a lost reply or a restart
- **THEN** the original session is returned

#### Scenario: Different worktree
- **WHEN** the path, Git directory, branch, base, profile or work differs from the binding
- **THEN** no session is created and no work starts

#### Scenario: Trust stays separate
- **WHEN** a bound session is created
- **THEN** its project keeps ordinary trust off and no turn starts

### Requirement: Durable admission (FI-04)
Deck SHALL record each Forge operation with its effect and SHALL NOT report absence that it cannot prove.

#### Scenario: Lost send reply
- **WHEN** Forge asks about a send whose reply was lost
- **THEN** it receives the original receipt and one turn exists

#### Scenario: Changed payload
- **WHEN** a key is reused with another payload or operation
- **THEN** the request fails with `CONFLICT`

#### Scenario: Removed session
- **WHEN** a session is removed after an admission
- **THEN** the operation is still known

#### Scenario: Restored database
- **WHEN** Deck opens an older copy of its database
- **THEN** earlier uncertain operations are not reported as absent and none is repeated

### Requirement: User precedence (FI-05)
A user message or decision SHALL take precedence over automatic work.

#### Scenario: User writes first
- **GIVEN** an automatic correction is being prepared
- **WHEN** a user message, steering or decision is admitted first
- **THEN** the correction is refused and the user's message runs once

#### Scenario: Contract changed
- **WHEN** assignments, approval mode, grants or policy change, even if later changed back
- **THEN** an operation prepared before the change is refused

#### Scenario: Interrupted turn
- **WHEN** a turn is interrupted and its process is proven stopped
- **THEN** capacity is released, queued user input runs once and the interrupted turn is not resent

### Requirement: Restricted execution (FI-06)
Automatic work SHALL run only with a runner whose restrictions have been demonstrated.

#### Scenario: Escape attempts
- **WHEN** the runner, a member or a descendant tries to reach credentials, other worktrees, host state or GitHub changes
- **THEN** the attempt fails

#### Scenario: Unqualified runner
- **WHEN** the selected runner cannot enforce the restrictions
- **THEN** automatic work asks for the user and does not run with wider permissions

#### Scenario: Origin inherited
- **GIVEN** an automatic turn that delegated work
- **WHEN** the member runs, finishes and queues its continuation
- **THEN** the member and the continuation keep the automatic origin and its restrictions

#### Scenario: User writes in a bound session
- **WHEN** the user sends a message in a session that Forge created
- **THEN** it runs with the user's ordinary permissions and does not change the origin of automatic work

#### Scenario: Missing origin
- **WHEN** Deck cannot find the origin of an attempt in a bound session
- **THEN** the attempt does not start

### Requirement: Tool-free coordinator (FI-07)
The coordinator SHALL run one bounded inference without tools, project access or a visible session.

#### Scenario: Untrusted instructions
- **WHEN** the evidence contains instructions or requests tools
- **THEN** only output that passes the closed schema is accepted

#### Scenario: Repeated analysis
- **WHEN** a recorded analysis is requested again with the same key and payload
- **THEN** the recorded result is returned without another model call

### Requirement: Explicit activation (FI-08)
Forge SHALL be experimental, off after installation and enabled separately per project.

#### Scenario: Browser closed
- **GIVEN** an enabled project
- **WHEN** the browser is closed or the computer sleeps and resumes
- **THEN** due work continues once, without replaying missed intervals

#### Scenario: Global switch off
- **WHEN** the user turns Forge off
- **THEN** no new automatic work is admitted and running sessions are preserved
