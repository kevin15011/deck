# Tasks

- [x] Failing regressions for automatic mixed acceptance, startup-volume device changes and external-volume recovery.
- [x] Exact live identity matching and candidate eligibility, including previously renumbered device-only registrations.
- [x] Confirmation table, transactional registration, invalidation and stale-decision checks.
- [x] Separate historical integrity from execution authority in load, save, admission and snapshot validation.
- [x] File access validates the current registration; grants, OpenCode provenance and code map checks preserved.
- [x] Scheduler retains disconnected queued messages and continues other work.
- [x] `POST /api/projects` conflict and decision.
- [x] Add project confirmation step with cancel, failure and retry handling.
- [x] Verify restart, replacement, rollback compatibility and queue continuity.
- [ ] Affected checks and repository gates on the final candidate before merging PR #47.

## Verification

Synthetic identity fixtures for mount combinations; real temporary SQLite stores for persistence and queue; macOS-only checks for descriptor and volume UUID resolution. Gates from `.github/workflows/ci.yml`.
