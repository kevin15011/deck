# Skill delivery investigation (#40)

Candidate: `cb57bc1d84e507dba1bda44d1b8de445b4589e24`. This is a partial investigation; no historical sessions were inspected.

## Reproduction matrix

Run from the repository root with the project's shared Cargo environment and lock. The Rust tests use hermetic fixtures; they do not run autonomous model peers.

| Case | Command | Coverage and status |
| --- | --- | --- |
| Role and runner startup | `cargo test --locked -p deck2 --lib session_mcp::tests::codex_advertises_admitted_new_task_roles` | Exercises Codex and Claude lead instruction construction with assigned roles. Not run in this investigation. |
| Packaged role startup | `cargo test --locked -p deck2 --lib session_roles::tests::packaged_role_prompts_are_bounded_and_reference_available_skills` | Checks packaged role prompts and index. Not run. |
| Search then explicit load | `cargo test --locked -p deck2 --lib session_mcp::tests::selected_skill_delivery_is_attempt_scoped_and_revoked_live` | Fixture searches, loads and checks attempt-scoped delivery; it does not establish autonomous discovery. Waiting for shared Cargo lock. |
| Projection and retry | `cargo test --locked -p deck2 --lib session_mcp::tests::packaged_skill_projection_keeps_receipts_and_retries_distinct` | Fixture exercises lead/member projection, SSE and retries. Not run. |
| UI display | `bun test frontend/src/skills-loaded.test.tsx` | Passed: 2 tests, 142 ms. Checks grouping and empty evidence. |
| Routine task | No existing autonomous-peer scenario identified | Pending: demonstrate a task without relevant skills and inspect its own attempt. |
| Named versus discovered skill across two member roles and adapters | No existing autonomous-peer matrix identified | Pending: drive simulated peers through both adapters and inspect their attempt-specific content and projection. |

## Observations and limits

`session_roles.rs` appends packaged guidance and an index to role instructions. `session_mcp.rs` records explicit successful loads; `frontend/src/skills-loaded.tsx` displays recorded loads. Startup guidance, searches and application of guidance are not equivalent to explicit recorded loads. An empty display therefore does not prove no guidance reached an agent.

In the prior live attempt, a search for systematic debugging returned `debugging-and-error-recovery`; an explicit load of `deck-verification` returned its content to that attempt. These observations do not establish cross-runner behavior or autonomous selection. The fixture source checks search, delivery and projection, but source inspection is not an execution result.

No first divergence or production defect has been established. Do not force loads or change authorization based on the count shown. Complete the pending matrix before proposing a product fix; retain attempt-specific tool results and projected records, and separately assess whether a peer followed the guidance.
