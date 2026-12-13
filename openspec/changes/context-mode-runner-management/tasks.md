## 1. Diagnosis and design

- [x] 1.1 Trace each incident symptom and separate observed facts from hypotheses.
- [x] 1.2 Document runner support, native mechanisms, ownership, and other managed tools.
- [x] 1.3 Decide installation boundaries, state model, trust, migration, verification, and runtime retirement.

## 2. Implementation

- [x] 2.1 Implement common policy, observations, lifecycle actions, locking and recovery.
- [x] 2.2 Connect runner adapters and migrate recognizable legacy configuration safely.
- [x] 2.3 Reconcile drift at startup, during operation and at dispatch without disrupting active attempts.
- [x] 2.4 Expose effective status, recovery and pending changes in Settings.

## 3. Verification

- [ ] 3.1 Exercise each adapter with isolated homes, competing writers, external upgrades, failure, offline and uninstall scenarios.
- [ ] 3.2 Verify real MCP initialization, tool exposure and single hook delivery where available.
- [x] 3.3 Verify active Lead, multiple members, queue, restart and negative identity cases.
- [x] 3.4 Complete independent review, affected checks and full suite. Record exact limitations before release.

See [verification](verification.md) for the runner matrix. The two open items track incomplete native coverage, including real upgrade channels and automatic hook delivery. Fixture successes do not close those gaps.
