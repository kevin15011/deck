# Tasks

Each item is one reviewable pull request. The numbers match `deck-forge-v0-1`.

- [x] 9A. Host profile snapshots: storage, resolution, revisions and authenticated endpoints (FI-01). The settings screen arrives with 12A
- [x] 9B. Private supervised channel, profile discovery and read-only status (FI-02). Depends on 9A
- [x] 10A. Worktree binding, storage incarnation and recoverable session creation (FI-03, FI-04). Depends on 9B
- [x] 10B. Shared admission, durable send, session projection and recovery, against a fake runner (FI-04, FI-05). Depends on 10A
10C qualifies one real runner under restricted execution (FI-06). It depends on 10B and lands as five pull requests. Automatic execution stays refused until the last one.

- [ ] 10C.1. Execution origin: persist who authorized each receipt and member attempt, inherit it through delegation and outcome continuations, and keep it through recovery
- [ ] 10C.2. Whole-process confinement on Linux and macOS arm64, with hostile fixtures. Depends on the provider decision for its network policy
- [ ] 10C.3. Restricted Codex transport with a closed set of Deck tools. Depends on 10C.1, 10C.2 and the provider decision
- [ ] 10C.4. File changes checked against the binding, and local commits made by Deck. Depends on 10C.1
- [ ] 10C.5. Start the real worker after an admitted send, check the binding at member launch and before tools that change files, and qualify only the combinations that passed. Depends on 10C.2, 10C.3 and 10C.4
- [ ] 11. Tool-free coordinator (FI-07). Depends on 9B
- [ ] 12A. Experimental settings, installation, profile import and project authorization (FI-08). Depends on 9B and a signed Forge release. Must include the reauthorization that ends an uncertain storage incarnation; until then Forge admits no new session on that database. Must also let the user continue a bound session when Forge is off or removed
- [ ] 12B. Timer, wake-up and visible queue status (FI-08). Depends on 10C.5, 11 and 12A. Forge samples CPU for five seconds on every `status` call, so load it in the background
- [ ] 13. End-to-end acceptance with separate state and a sandbox repository. Publishing to a real repository needs the user's explicit authorization

## Gates

Focused tests while editing. On the final candidate: `bun run typecheck`, `bun test frontend/src`, `bun run build`, `cargo check --locked -p deck2` and `cargo test --locked -p deck2`. Follow `AGENTS.md` for the single Cargo directory, cleanup and the 20,000-line diff limit.
