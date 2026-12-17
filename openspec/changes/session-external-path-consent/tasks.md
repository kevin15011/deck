# Implementation and verification

## Current scope

- [x] Audit Deck-selected runtime profiles and approval checks for each admitted runner.
- [x] Trace and verify location-only handling for Codex, connected OpenCode and scoped investigators. Keep unrelated native permissions and assigned scope intact.
- [x] Check provider-facing and host-side boundaries on macOS and trace Linux member visibility in source. Linux execution remains unverified.

- [x] Reproduce eligible external operations prompting or failing in the current candidate.
- [x] Remove separate external approval from the runner flows and retain existing history.
- [x] Verify provider protocol replies in isolated fixtures and absence of location cards, including worktrees, read-only roles, writes, protected targets, cancellation and restart.
- [x] Review the permission boundary independently and check the final path policy candidate.

## Earlier consent implementation

- [x] Trace the existing member gates and confirm the session-scoped decision.
- [x] Reproduce the silent external denial in an isolated runner fixture.
- [x] Implement validated target classification, existing decision presentation, scoped grant reuse and revocation.
- [x] Connect eligible native operations, preserve role checks and document other runner boundaries.
- [x] Test exact file and directory scope, cross-agent reuse, persistence, denial, duplicate requests, cancellation, trust changes and path substitution.
- [x] Verify progress and queue continuity with the daemon running and after restart.
- [x] Complete independent security review and targeted re-execution before handoff.

## First candidate

The first macOS ACP fixture received a denial before a card could be presented. On the provisional candidate f0ffab1f, the Lead reran the four cases selected by `cargo test --locked -p deck2 --lib -- external_path claude_sdk_member_assignments_and_outcomes` in 13.48s. All passed. The independent static review identified gaps outside these cases.

## Revised candidate

The Lead checked all six findings against the revised source, reran the six targeted cases, and recorded individual resolutions. The second Antigravity reviewer stopped after a permission denial without a report. The first review and the Lead's independent checks are the evidence for these tasks. See verification.md for scope and limitations.
