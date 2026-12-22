# Claude permission checks

The original prompt and action were not supplied. These are controlled SDK requests, not a reconstruction of the user's session. The peer asks for tool permission and records the host response. It never executes the Git probes.

| Case | Effective policy and observed result |
| --- | --- |
| Trusted Lead, fresh and reused | Under YOLO the SDK received permission for the fixture shell operation and user MCP call without a pending Deck decision. In Ask first, Deck surfaced decisions for those operations. |
| Lead switch during an active turn | The current turn kept its admitted policy. The next queued turn received the new policy and preserved the thread without reusing an incompatible process. |
| Trusted writable and investigative members, fresh and resumed | YOLO allowed ordinary shell probes. Ask first presented the nontrivial shell probe to Deck. A protected Git request still reached member review under YOLO. Investigative members could not write. |
| Untrusted workspace and private runtime data | YOLO did not turn the restricted probes into authorized operations. |

The shell fixture requests `printf probe > probe.log && cat probe.log`. Deck records the Bash operation and command in a review decision when applicable. The controlled peer does not display an independent native permission dialog. The tests inspect the returned tool behavior and decision metadata.

The existing trusted Claude Lead policy differs from the member policy as documented in `claude-yolo-parity/brief.md`. Under that policy the SDK keeps Lead Bash arguments private and the host checks live authorization. The Lead simulation observed an allow reply even for the protected Git probe. A member's protected Git review must not be inferred from the Lead outcome, or vice versa. No production Lead authorization was changed by these tests.

Four checks passed on the macOS fixture using the canonical CI temporary directory. The shared build and test invocation took 138.66 seconds including lock wait, with 9.44 seconds spent in tests.

```sh
cargo test --locked -p deck2 --lib -- claude_sdk_lead_yolo_permissions_and_process_reuse claude_sdk_lead_permission_matrix claude_sdk_member_permission_matrix claude_apply_uses_yolo_after_toggle_during_the_lead_turn
```

The combined candidate adds the same literal `git worktree list` request to both member adapters. The Claude SDK fixture confirmed an allow response in YOLO and a fresh review decision with no reusable scopes in Ask first for both investigative and writable roles. The Antigravity ACP fixture confirmed the YOLO outcome. In the merged worktree, 8 tests passed in 8.79 seconds (122.16 seconds including lock wait and compilation).

```sh
cargo test --locked -p deck2 --lib -- claude_sdk_member_permission_matrix agy_member_mode_switch_applies_to_fresh_and_resumed_tasks permission_bounds::
```
