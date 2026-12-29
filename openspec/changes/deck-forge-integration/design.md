# Design

Paths starting with `H/` are under `crates/host/src/`, and `F/` under `frontend/src/`.

## Ownership

| Deck | Forge |
|---|---|
| Installation, integrity and binary selection | Worktree creation and Git reconciliation |
| Browser authentication and explicit authorization | Project configuration and queue |
| Profile revisions and provider credentials | Eligibility, GitHub evidence and publication |
| Restricted bindings, session admission and receipts | Correction budgets and readiness |
| Timer, cancellation and shutdown | Next wake time |

Deck stores a small authorization record per project and leaves the workflow ledger to Forge.

## Findings that shape the design

1. `launcher.json` holds an administrator credential (`H/main.rs:127-185`). Forge receives neither that file nor its path, any cookie or a generic authenticated client.
2. Registering a project leaves it untrusted (`H/projects.rs:429-452`). Trust is per project. Forge execution uses its own session-bound authorization and never sets project trust.
3. `set_approvals` changes the approval mode without advancing the contract revision (`H/session_contract.rs:66-81`). An optimistic check on that revision is not enough.
4. Removing a session deletes its receipts (`H/sessions.rs:466-506`). A missing receipt does not prove that nothing was admitted.
5. A settled receipt can still have a live worker. A terminal phase does not prove that execution stopped.
6. `relay` does not confine a runner to its worktree. Trusted external access and earlier consent can release operations.
7. No tool-free inference call exists. Claude's `accountRead` only reads account data.

## Storage

`STATE_SCHEMA` stays at 18. New data goes in independent tables behind the additive `schema_revision`, so a rollback binary keeps working. Data about existing records is keyed by their durable IDs.

| Record | Content |
|---|---|
| `forge_profiles` | Profile ID, revision, name, fully resolved assignments, creation time, retirement |
| `forge_authorizations` | Project binding and filesystem identity, policy revision, enabled state, configuration digest, permitted effects |
| `forge_sessions` | Parent project, work ID, execution project, session ID, profile revision, worktree and Git identities, branch, base, policy revision |
| `forge_operations` | Scope, key, operation, typed payload digest, receipt identity, state, settlement evidence |

Create each table in the slice that first uses it. None stores prompts, transcripts, tokens, executable paths or grants.

### Storage incarnation

Forge must detect that Deck's database was restored or replaced, because a missing operation record would otherwise look like proof of absence. The `hostId` sent in hello is a Forge-specific incarnation ID, separate from the existing host UUID.

Keep the incarnation ID and a counter in the database, and the same pair in a private file outside it. Write the higher counter to the file, durably, before each operation record commits. When Deck opens the store, a file counter ahead of the database by more than the one permitted unfinished write, a different ID or a missing side means that continuity is uncertain. Deck then creates a new incarnation. Forge already refuses to look up an attempt under a changed host, so uncertain work goes to attention.

A counter exactly one ahead is ambiguous: it can be an unfinished write or a restore from just before the last commit. Record the operation type, key and digest in the file with the counter. Rotate, unless the operation is replayed with that same key and digest, in which case it is answered as `unknown`.

Every writable open maintains the incarnation, so ordinary Deck keeps one small private file beside its database. The authorization and receipt tables are created only when Forge is enabled, and the binding indexes and triggers with the first bound session. Read-only status never creates them.

Once continuity is uncertain, a missing record is answered as `unknown` and no new session is admitted. This survives restarts. 12A must provide the explicit reauthorization that ends it.

## Profiles

Browser profiles stay as they are. The user explicitly saves one to the host. The host resolves inherited defaults, validates every resolved assignment and stores an immutable revision. Editing a profile creates a revision and requires the revision being replaced. Existing work keeps its revision. An unavailable model is shown as unavailable and never substituted.

Validity and availability are separate. Unknown roles and malformed assignments are rejected. A well-formed assignment whose model is unavailable today can be stored and is reported as unavailable. `coordinatorAvailable` stays false until task 11 qualifies a provider.

## Private channel

Start `deck-forge rpc --state-dir <absolute> --project-id <opaque> --project <absolute>` through the owned child process primitives in `H/platform/child.rs`. The host chooses both paths. A wire value never supplies them.

- Follow the framing, limits and deadlines in Forge's `protocol-v1.md`. Test against the shared vectors generated from its grammar.
- Create a fresh nonce and capability per invocation. The capability travels only in hello and in later request envelopes. It never appears in arguments, environment, logs, stored state or errors.
- Pass an allowlisted environment. GitHub credentials reach Forge through the user's `gh` configuration. They never reach a runner child or a model.
- Serve Forge's requests while waiting for its answer. A nested call does not extend the original deadline.
- Cancel by terminating and reaping the whole process group. The outcome of an unanswered change stays unknown until reconciled.
- Production starts only a verified, admitted release. `DECK_FORGE_BIN` works only in an explicit development launch with separate Deck and Forge state.

## Sessions

`session.create` validates the authorization, the profile revision and the worktree, then commits the execution project, session and operation record in one transaction. It starts no turn.

The binding covers: parent project and filesystem identity, common Git directory identity, worktree identity, branch, base, work ID, execution project, session, profile revision and policy revision. Deck checks the identities itself and compares them with those Forge sends. It checks again at admission, queue claim, native startup, member launch and before tools that change files.

A first send requires the branch to be exactly at the recorded base. A later one requires the recorded base to be an ancestor of the branch head, so new commits are accepted and rewritten history is refused. The startup check also applies to messages the user sends in a bound session, and it needs the Forge state directory. While Forge is not loaded, or after the worktree changes branch, those messages fail with an explanation. 12A decides how the user takes such a session over.

`session.send` shares one admission core with the browser. The operation record commits with the normal receipt before any worker starts. No model call, network access or child process runs under those locks.

`expectedContractRevision` is an effective Forge revision. It advances when assignments, approval mode, generation, grants or restricted policy change. Returning a setting to its earlier value does not restore an earlier revision. Opening or resolving a decision also advances it, so a correction prepared before the decision is refused.

`canSubmit` requires current authorization, the expected revision, no newer user message or steering, no queued input or blocking decision, a proven stop of any previous attempt, and available capacity. Compare durable admission order, never clock times. The same projection serves `session.get` and the final check inside admission. A user message always wins.

Same key and payload returns the original receipt. Same key with a different payload or operation returns `CONFLICT`. Operation records survive session removal.

## Restricted execution

The runner may use its worktree, private scratch space and the Git metadata needed for a local commit. It gets no credentials, host configuration, launcher record, Forge state, other worktrees, GitHub changes, unrestricted MCP servers, hooks or plugins. The limits cover delegated members and descendants, and survive resume and process reuse. Ordinary session consent does not apply.

Deck qualifies one runner first, with real confinement tests on each platform. A runner that is not qualified gets `APPROVAL_REQUIRED` for automatic work. Deck never falls back to an unrestricted mode or YOLO. If confinement prevents a safe commit, Deck adds a narrow local commit operation and does not open the shared Git directory.

### Execution origin

The binding says where a session runs. It does not say who authorized a turn, because the user can also write in a bound session. Each receipt and member attempt therefore carries an immutable origin, stored under its own ID.

| Input | Origin |
|---|---|
| `session.send` from Forge | Automatic, captured at admission |
| Delegated member | Inherited from the attempt that delegated it |
| Continuation after a member finishes | Inherited from the originating receipt |
| Browser message | User |

An automatic origin never gains permissions from a user message, and a user message never inherits the automatic restrictions. Neither origin resumes or reuses the other's runner process or native thread. A record that should have an origin and does not is refused. Recovery reads the stored origin and never infers it.

### First candidate

Codex `app-server`, in a new process for each attempt, with its native commands disabled and a closed set of tools supplied by Deck. Deck already runs a scoped Codex this way for read-only investigation. None of the four installed runners qualifies today, and native permission rules or Deck's own permission relay are not confinement.

Deck makes the local commit. The runner never reaches Git metadata, because a linked worktree shares its objects and most of its refs with the user's repository. The commit runs no hooks, filters or signing, advances only the bound branch from the expected parent, and records its intent so an interrupted commit is reconciled and not repeated.

Fast checks such as a version string do not qualify a runner. Qualification is tied to the exact executable, operating system, provider and policy, and is proved by operations that must succeed and operations that must fail.

### Open decisions

These need the user, and 10C.1 and 10C.4 do not depend on them.

1. **Model provider.** The runner either signs in with the user's existing Codex account, which its own process can read, or uses a local model that needs no credential.
2. **Project commands.** The first version either runs no project commands and relies on the pull request's checks, or adds a separate confined environment for them.

## Coordinator

One bounded inference through a qualified provider, with no tools, project access, persistence or visible session. Record the validated result under its key before answering. A replay returns the recorded result. An analysis changes nothing outside Deck, so when no result was recorded and the earlier process is proven stopped, the call may run again. The first recorded result wins.

## Order

Tasks 9A to 13 in `tasks.md` are separate pull requests. Automatic execution stays unavailable until 10C.5 passes.
