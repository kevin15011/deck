# Interrupted session recovery inventory

Read-only observations from the affected session, 2026-12-11, America/Bogota. Baseline 9381c467. The 13 apply-deep attempts include four completed, three failed and six cancelled. One additional apply-fast was cancelled.

At 20:26:26.945 event 854567 made the Lead uncertain and no cancellation request. Events 854568–854571 cancelled four accepted tasks. Events 854573, 854577 and 854580 ended the three running attempts. The error returned by read_wire identifies an empty closed receiver. A saturated channel followed by a failed attempt to enqueue an error can produce it. The original transport error and channel depth were not recorded. Persisted output deltas can be batched. Event counts are insufficient to reconstruct wire occupancy.

Event 854914 later recorded the stopped Lead as failed, retaining context and 3207 characters. At the next investigation one of seven later outcome receipts had completed and six were cancelled. Do not resubmit those receipts. The task ledger still provided their evidence. Earlier member failures and configuration timing are recorded in ../context-mode-runner-management/diagnosis.md.

| Assignment | Preserved source | Remaining work |
| --- | --- | --- |
| Shared coordinator | context_mode_generation.rs, context_mode_preferences.rs and lifecycle tests | Fingerprint inputs, scoped atomic preferences and tests are detached from the lifecycle scaffold. Admission exclusion, coordinator and validation remain incomplete. |
| Codex migration | context_mode_codex_tests.rs | Fixtures exercise legacy settings and duplicates. Migration is unimplemented. |
| Codex runtime | native_reuse_test.rs | Two regressions specify same-version replacement and pre-dispatch optional isolation. No production fix was reported. |
| Four queued assignments | No dispatched work | Claude, OpenCode, Antigravity and Settings remain pending. |

Lead had split context_mode_api.rs from context_mode_runner.rs and drafted context_mode_lifecycle.rs. The referenced OpenCode module does not exist. The separate context_mode_probe.rs experiment verified a package transport only. No cancelled attempt supplied a verified implementation. Preserve all partial files without launching prior attempts.

Seven outcome receipts followed the interrupted Lead. The first completed. The second recorded an acknowledged interruption. Five recorded pre-dispatch cancellation. All six cancelled receipts have cancel_requested set. This differs from the original Lead failure. Outcome admission uses the durable queue and a deterministic ID derived from the member task and attempt. Notifications are distinct from the reports retained by the task store.

Codex 0.177.3 generated schemas confirmed optional nullable turnId on hook/started, hook/completed and thread/goal/updated. Those three require threadId. warning, mcpServer/startupStatus/updated and mcpServer/oauthLogin/completed can omit threadId or supply null. The command approval, output delta and item lifecycle require threadId and turnId. Turn completion requires threadId and nested turn.id. The actual rejected envelopes for the two affected members remain unknown.

## Subsequent integration

The continuity candidate connects the Codex artifact fingerprint to process selection and verifies the isolated optional-runtime path. The Settings API remains compatible. The standalone lifecycle types, preferences, migration tests and package probe are still partial work. No production configuration or historical receipt was rewritten. See [verification](verification.md) for the new regression evidence.
