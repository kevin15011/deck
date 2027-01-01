# Tasks

Each item is one reviewable pull request. The numbers match `deck-forge-v0-1`.

- [x] 9A. Host profile snapshots: storage, resolution, revisions and authenticated endpoints (FI-01). The settings screen arrives with 12A
- [x] 9B. Private supervised channel, profile discovery and read-only status (FI-02). Depends on 9A
- [x] 10A. Worktree binding, storage incarnation and recoverable session creation (FI-03, FI-04). Depends on 9B
- [x] 10B. Shared admission, durable send, session projection and recovery, against a fake runner (FI-04, FI-05). Depends on 10A
- [x] 10C. Run Forge work in ordinary Deck sessions (FI-06): any runner, the profile's approval mode, the parent project's trust, and a real worker after an admitted send. Remove the runner qualification gate and the binding check on the user's own messages. Depends on 10B
- [x] 11. Ordinary visible coordinator and project-scoped Forge session tools (FI-07). Extend the authenticated bridge for queue, context, durable decisions and issue creation. Reuse normal runner discovery and admission. Depends on 10C and the agreed Forge 8A/8B contract
- [x] 12A.1. Project Forge settings: one switch, GitHub repository, approval label, allowed people and target branch resolved through `gh`, a profile chosen from the ordinary runner, model and approval choices, optional coordinator instructions, and storage-incarnation reauthorization (FI-08). Until reauthorization, Forge admits no new session on a database with an uncertain incarnation. Depends on 10C. Uses the development Forge binary
- [ ] 12A.2. Verified installation of a Forge release admitted by size and SHA-256 (FI-08). Depends on 9B and a published compatible release
- [x] 12B.1. Autonomous timer, durable coalesced coordinator wake, session reuse and continuation, and idle inference avoidance (FI-07, FI-08). Turning Forge off must stop new work at once, even while a run of up to 300 seconds holds the bridge. Reauthorization must call Forge `host.rebind` so an already configured project can be enabled again. Depends on 11 and 12A.1
- [x] 12B.3. One list of saved profiles for sessions and Forge, and the main session limit in Deck's settings (FI-01, FI-05)
- [x] 12C.1. Protocol 2: remove approver, reviewer and expected check settings, accept the new status and evidence fields, and show the signed-in account (FI-08). Pairs with Forge 9F.1, 9F.2, 9F.4 and 9F.7
- [ ] 12C.2. Pull request status: corrections, waiting, ready and what needs the user (FI-07, FI-08). Pairs with Forge 9F.12
- [x] 12B.2. Queue, attention and PR status in the project's Forge section (FI-08). Load `work.list` and `work.inspect` in the background, because `status` samples CPU for five seconds and omits queued issues. Depends on 12B.1
- [ ] 13. End-to-end acceptance from issue creation and human approval through unattended launch, publication, correction and readiness. Include restart, lost replies, disabled state and unchanged-work checks. Use separate development state and a controlled repository. Publishing to a real repository needs the user's explicit authorization. Depends on 12B.2

## Gates

Focused tests while editing. On the final candidate: `bun run typecheck`, `bun test frontend/src`, `bun run build`, `cargo check --locked -p deck2` and `cargo test --locked -p deck2`. Follow `AGENTS.md` for the single Cargo directory, cleanup and the 20,000-line diff limit.
