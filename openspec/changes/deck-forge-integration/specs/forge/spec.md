# Deck Forge integration

## ADDED Requirements

### Requirement: Host profile revisions (FI-01)
Deck SHALL store the profiles used by Forge on the host as immutable revisions. Forge and ordinary sessions SHALL offer the same saved profiles, with one model per role.

#### Scenario: Choose a saved profile
- **WHEN** a user selects one of their saved profiles for Forge
- **THEN** the host stores every assignment with inherited defaults resolved
- **AND** the saved profile is unchanged

#### Scenario: No saved profile
- **WHEN** the user has no saved profile
- **THEN** the Forge settings say that one is needed and let the user create it
- **AND** the new profile is also available in sessions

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

#### Scenario: Trust follows the project
- **WHEN** Deck creates a session for a trusted project
- **THEN** the worktree has the same trust and no turn starts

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

#### Scenario: The user's slot stays free
- **GIVEN** Deck allows one concurrent Lead turn
- **WHEN** Forge has work to run
- **THEN** no Forge turn starts and the project settings explain the limit

#### Scenario: Change the limit
- **WHEN** the user changes the number of main sessions in Deck's settings
- **THEN** the new limit applies without a restart

#### Scenario: Settings are opened during automatic work
- **GIVEN** Forge has prepared a turn from the current session revision
- **WHEN** the user opens the project settings without changing them
- **THEN** the prepared turn remains valid

### Requirement: Ordinary execution (FI-06)
Forge work SHALL run in ordinary Deck sessions, with the runner, account and approval mode the user chose, and without restrictions that ordinary sessions do not have.

#### Scenario: Any runner
- **GIVEN** a profile that uses any runner available to ordinary sessions
- **WHEN** Forge sends work
- **THEN** the session runs it with that runner and its existing sign-in

#### Scenario: Approval mode
- **WHEN** a profile saves `relay` or `yolo`
- **THEN** its new sessions start in that mode and the user can change it in the session

#### Scenario: Permission prompt
- **WHEN** a session asks for permission
- **THEN** it waits for the user as an ordinary session does, and Forge does not answer

#### Scenario: User writes in the session
- **WHEN** the user sends a message in a session that Forge created
- **THEN** it runs as in any other session, even if Forge is off or the worktree changed branch

### Requirement: Autonomous session coordination (FI-07)

Deck SHALL use an ordinary visible coordinator session to review pending
Forge decisions and launch eligible work through project-scoped tools.
Approved work SHALL proceed without a further user request. Forge SHALL
establish assignment, approval and an exclusive claim before it offers
initial planning. Deck SHALL follow commands already admitted until they
settle when that authority is lost.

#### Scenario: Automatic pickup
- **GIVEN** an enabled project and an approved issue assigned to the signed-in GitHub user
- **WHEN** a scheduled scan discovers the issue
- **THEN** Deck wakes the coordinator with the pending decision
- **AND** the coordinator can read the issue and start a visible work session with its instructions

#### Scenario: No idle inference
- **GIVEN** no new or due decision
- **WHEN** scans, monitoring or reconciliation run
- **THEN** no coordinator model call occurs

#### Scenario: Same tools in an ordinary session
- **GIVEN** an ordinary Lead session of the enabled project
- **WHEN** the user asks it to inspect or start approved work
- **THEN** it uses the same Forge decisions and ledger as automatic scheduling

#### Scenario: Issue creation
- **WHEN** the user asks an ordinary session to create an issue
- **THEN** the model can inspect the project and submit a repository-appropriate description
- **AND** the result identifies an issue awaiting approval and says whether it is assigned to the user
- **AND** no Forge tool applies the approval label

#### Scenario: Corrective follow-up
- **GIVEN** a failed check, review finding or conflict that requires judgment
- **WHEN** the coordinator requests a validated correction
- **THEN** Forge can admit one follow-up to the original work session
- **AND** existing correction limits and user precedence apply

#### Scenario: Assignment lost during work
- **WHEN** the issue is reassigned or its approval is removed while a command runs
- **THEN** Deck lets that command finish, and says that Forge will stop after it and publish nothing

#### Scenario: Repeated wake or lost reply
- **GIVEN** an admitted wake or an accepted Forge decision
- **WHEN** delivery is retried or the host restarts
- **THEN** Deck recovers the existing receipt and Forge preserves the work identity
- **AND** neither a duplicate worker nor a duplicate corrective turn is created

#### Scenario: Coordinator unavailable or busy
- **WHEN** its runner is unavailable, its session is executing or user input is pending
- **THEN** Deck preserves the pending decisions without starting a competing coordinator
- **AND** no substitute runner is selected

#### Scenario: Coordinator continuation
- **WHEN** the coordinator is closed or cannot continue in its current context
- **THEN** Deck preserves work and decision references for a visible continuation
- **AND** an uncertain or interrupted turn is never automatically resent

### Requirement: Explicit activation (FI-08)
Forge SHALL be experimental, off after installation and enabled separately per project. One enablement SHALL authorize the whole automatic workflow, from claiming an assigned and approved issue to correcting its pull request. Deck SHALL NOT ask for a list of approvers or reviewers.

#### Scenario: Nothing assigned
- **GIVEN** a complete scan that found approved issues
- **WHEN** none is assigned to the signed-in GitHub user
- **THEN** the project settings say so and name that account

#### Scenario: Browser closed
- **GIVEN** an enabled project
- **WHEN** the browser is closed or the computer sleeps and resumes
- **THEN** due work continues once, without replaying missed intervals

#### Scenario: Global switch off
- **WHEN** the user turns Forge off
- **THEN** no new automatic work is admitted and running sessions are preserved

#### Scenario: One project switch
- **WHEN** the user enables Forge for a trusted project
- **THEN** the same project authorization enables scheduling and session tools
- **AND** no additional runner qualification or Forge-specific confirmation is requested

#### Scenario: Project instructions
- **WHEN** the user changes the project's coordinator instructions
- **THEN** subsequent automatic coordinator turns use the updated instructions
- **AND** existing work identities and admitted commands remain unchanged
