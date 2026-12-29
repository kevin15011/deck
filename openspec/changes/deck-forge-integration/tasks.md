# Tasks

Each item is one reviewable pull request. The numbers match `deck-forge-v0-1`.

- [x] 9A. Host profile snapshots: storage, resolution, revisions and authenticated endpoints (FI-01). The settings screen arrives with 12A
- [x] 9B. Private supervised channel, profile discovery and read-only status (FI-02). Depends on 9A
- [x] 10A. Worktree binding, storage incarnation and recoverable session creation (FI-03, FI-04). Depends on 9B
- [x] 10B. Shared admission, durable send, session projection and recovery, against a fake runner (FI-04, FI-05). Depends on 10A
- [ ] 10C. Run Forge work in ordinary Deck sessions (FI-06): any runner, the profile's approval mode, the parent project's trust, and a real worker after an admitted send. Remove the runner qualification gate and the binding check on the user's own messages. Depends on 10B
- [ ] 11. Coordinator model call (FI-07), with the model the user chose in the profile. Depends on 9B
- [ ] 12A. Experimental settings, installation, profile import and project authorization (FI-08). Depends on 9B and a signed Forge release. Must include the reauthorization that ends an uncertain storage incarnation; until then Forge admits no new session on that database. One switch per project enables the work. It asks for nothing else
- [ ] 12B. Timer, wake-up and visible queue status (FI-08). Depends on 10C, 11 and 12A. Forge samples CPU for five seconds on every `status` call, so load it in the background
- [ ] 13. End-to-end acceptance with separate state and a sandbox repository. Publishing to a real repository needs the user's explicit authorization

## Gates

Focused tests while editing. On the final candidate: `bun run typecheck`, `bun test frontend/src`, `bun run build`, `cargo check --locked -p deck2` and `cargo test --locked -p deck2`. Follow `AGENTS.md` for the single Cargo directory, cleanup and the 20,000-line diff limit.
