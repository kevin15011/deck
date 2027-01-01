# Design

Paths starting with `H/` are under `crates/host/src/`, and `F/` under `frontend/src/`.

## Ownership

| Deck | Forge |
|---|---|
| Installation, integrity and binary selection | Worktree creation and Git reconciliation |
| Browser authentication and explicit authorization | Project configuration and queue |
| Profile revisions and provider credentials | Eligibility, GitHub evidence and publication |
| Worktree bindings, session admission and receipts | Correction budgets and readiness |
| Timer, cancellation and shutdown | Next wake time |

Deck stores a small authorization record per project and leaves the workflow ledger to Forge.

## Findings that shape the design

1. `launcher.json` holds an administrator credential (`H/main.rs:127-185`). Forge receives neither that file nor its path, any cookie or a generic authenticated client.
2. Registering a project leaves it untrusted (`H/projects.rs:429-452`). Trust is per project. A worktree project takes its parent's trust.
3. `set_approvals` changes the approval mode without advancing the contract revision (`H/session_contract.rs:66-81`). An optimistic check on that revision is not enough.
4. Removing a session deletes its receipts (`H/sessions.rs:466-506`). A missing receipt does not prove that nothing was admitted.
5. A settled receipt can still have a live worker. A terminal phase does not prove that execution stopped.
7. No tool-free inference call exists. Claude's `accountRead` only reads account data.

## Storage

`STATE_SCHEMA` stays at 18. New data goes in independent tables behind the additive `schema_revision`, so a rollback binary keeps working. Data about existing records is keyed by their durable IDs.

| Record | Content |
|---|---|
| `forge_profiles` | Profile ID, revision, name, fully resolved assignments, creation time, retirement |
| `meta`, key `forge-approvals:<profile>:<revision>` | Approval mode of that profile revision. A missing entry means `relay` |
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

Forge uses the profiles that the user saves for sessions, with a model per role. Both places offer the same list. When the user chooses one for Forge, the host resolves inherited defaults, validates every resolved assignment and stores an immutable revision. Editing a profile creates a revision and requires the revision being replaced. Existing work keeps its revision. An unavailable model is shown as unavailable and never substituted.

Validity and availability are separate. Unknown roles and malformed assignments are rejected. A well-formed assignment whose model is unavailable today can be stored and is reported as unavailable. Coordinator availability follows ordinary runner and model discovery for the selected profile's Lead assignment. No separate provider qualification or inference interface is required.

## Private channel

Start `deck-forge rpc --state-dir <absolute> --project-id <opaque> --project <absolute>` through the owned child process primitives in `H/platform/child.rs`. The host chooses both paths. A wire value never supplies them.

- Follow the framing, limits and deadlines in Forge's `protocol-v1.md`. Test against the shared vectors generated from its grammar.
- Create a fresh nonce and capability per invocation. The capability travels only in hello and in later request envelopes. It never appears in arguments, environment, logs, stored state or errors.
- Pass an allowlisted environment. GitHub credentials reach Forge through the user's `gh` configuration. Forge never puts them in a prompt or a model call.
- Serve Forge's requests while waiting for its answer. A nested call does not extend the original deadline.
- Cancel by terminating and reaping the whole process group. The outcome of an unanswered change stays unknown until reconciled.
- Production starts only a verified, admitted release. Until Deck installs one, it uses the executable that the user places at `${XDG_DATA_HOME:-~/.local/share}/deck-forge/deck-forge`. Only a host on Deck's usual state directory uses it, with Forge state in the sibling `deck-forge` directory. A missing executable leaves Forge unavailable and creates nothing. Each project still starts with Forge off.
- `DECK_FORGE_BIN` works only in a launch that names `--forge-dev-state-dir`. That launch replaces the installed executable and may use any Deck state directory. Forge state always stays in its own private directory outside Deck state.

## Sessions

`session.create` validates the authorization, the profile revision and the worktree, then commits the execution project, session and operation record in one transaction. It starts no turn.

The binding covers: parent project and filesystem identity, common Git directory identity, worktree identity, branch, base, work ID, execution project, session, profile revision and policy revision. Deck checks the identities itself and compares them with those Forge sends, when it creates the session and before it admits each Forge message.

A first send requires the branch to be exactly at the recorded base. A later one requires the recorded base to be an ancestor of the branch head, so new commits are accepted and rewritten history is refused. These checks run when Forge sends. They never block a message the user writes in the session, whether or not Forge is loaded.

`session.send` shares one admission core with the browser. The operation record commits with the normal receipt before any worker starts. No model call, network access or child process runs under those locks.

`expectedContractRevision` is an effective Forge revision. It advances when assignments, approval mode, generation, grants or Forge policy change. Returning a setting to its earlier value does not restore an earlier revision. Opening or resolving a decision also advances it, so a correction prepared before the decision is refused.

`canSubmit` requires current authorization, the expected revision, no newer user message or steering, no queued input or blocking decision, a proven stop of any previous attempt, and available capacity. Compare durable admission order, never clock times. The same projection serves `session.get` and the final check inside admission. A user message always wins.

Same key and payload returns the original receipt. Same key with a different payload or operation returns `CONFLICT`. Operation records survive session removal.

## Execution

Deck runs the work and Forge does not. Forge uses `git` and `gh` to manage worktrees, issues and pull requests. A Forge session is an ordinary Deck session whose directory is the worktree:

- The user chooses any runner and model that ordinary sessions offer. The runner uses the account it is already signed in to.
- The profile stores the approval mode with the same two choices as an ordinary session, `relay` or `yolo`. New profiles start in `relay`. The user can change the mode in the session at any time.
- The worktree project takes the parent project's trust when it is created. The parent must be trusted for Forge to be enabled.
- Tools, commands, delegation, permission prompts and process reuse follow the ordinary rules. There is no separate sandbox, tool list, runner qualification or extra consent.
- A permission prompt waits for the user in the session, as it always does. Forge sees `waiting_approval` and moves on with other work.

The instructions ask the session to commit in its branch and leave the push and the pull request to Forge.

This replaces an earlier plan to confine the runner and qualify one at a time. The user rejected it on 2026-12-29: ordinary sessions already have a permission model, and extra blocks made Deck worse in the past.

## Coordinator and project tools

An enabled project has at most one current visible coordinator session.
Deck creates it lazily through ordinary session creation using the selected
profile, approval mode and existing runner sign-in. It belongs to the
parent project and has no Forge worktree binding.

Deck exposes deck_forge_list, deck_forge_read, deck_forge_start,
deck_forge_follow_up, deck_forge_resolve and deck_forge_create_issue
through the existing session MCP inventory for ordinary Lead sessions of
the enabled project. The coordinator uses that same inventory.

Resolve the live project from session authority and check enablement at
invocation. The caller supplies no project root, credentials, runner
executable or target session ID. Use the private Forge channel for
work.list, work.context, work.decide and issue.create. Retain existing
Forge callbacks for actual worker creation, admission and observation.

The timer performs scans and reconciliation without a model. A new or
due decision schedules one coalesced coordinator turn. A stable wake
identity and the ordinary command receipt commit together before worker
dispatch. Hold no private RPC invocation lock while the model runs.

The turn receives bounded work and decision references, shipped defaults
and the project's optional coordinator instructions. The model reads
evidence, inspects the project and requests starts, fixes, waits or user
decisions. Automatic turns do not create speculative issues.

While busy or awaiting user input, preserve pending decisions. Respect
ordinary user precedence. After closure or context exhaustion, reuse
ordinary continuation or create a visible replacement only after the
previous execution is settled. Never automatically resend an interrupted
turn. Preserve uncertain outcomes for recovery.

A decision still pending after a settled turn gets at most three
automatic turns, spaced by five and then thirty minutes. Each is a new
turn that rereads the queue, and Forge accepts a decision only once. After
the third, or when the user cancelled the turn, it needs visible attention.
An interrupted or failed turn does not block new decisions.

Unavailable runners leave decisions queued and visible. No substitution
occurs. Unchanged scans, pending checks and routine progress produce no
model calls. No coordinator process needs to remain running while idle.

The project switch enables scheduling and Forge tools together. Turning
it off prevents new automatic admissions while preserving ordinary
sessions, history and outstanding-effect recovery.

Issue creation is available for user-described needs. The model follows
repository templates, checks existing issues, inspects relevant code and
writes verifiable acceptance criteria. Forge creates the issue without
approval. Someone applies the approval label on GitHub.

### Assigned issues and pull request blockers

Forge's `assigned-issues-and-blockers.md` defines protocol 2. A user's Forge
works on approved issues assigned to that user's GitHub account. It claims
each one on GitHub before it offers a planning decision, so a wake never
spends a model call on work held by another computer. Forge owns claims,
labels, replies and resolved conversations. Deck exposes none of them as
session tools.

Issue creation assigns the signed-in GitHub user. Feedback decisions carry
one disposition per finding. Losing an assignment or approval adds no
cancellation call: Forge follows the admitted command until it settles.

The settings contain no approver, reviewer or expected check lists.
The scheduler also reads the bounded status of each pull request, so
corrections, waiting, readiness and exceptions are visible without a
coordinator message.

## Host scheduling and lifecycle

Forge turns count as automatic in Deck's Lead budget. They never take the
slot reserved for the user. With a budget of one, no Forge turn runs, and
the project settings explain why. The user changes the budget in Deck's
settings, from one to six main sessions.

Forge starts after managed startup is admitted and stops with every host
shutdown path. Restart and activation keep the development options.

Reading project settings has no effect on prepared turns. Only a changed
authorization advances the revision of bound sessions.

## Order

Tasks 9A to 13 in `tasks.md` were reviewed as separate pull requests. The
finished ones reach `main` together, combined with the work merged there
in the meantime. The remaining ones stay separate.
