# Implementation sequence

- [x] Trace current ownership and decide the managed process model.
- [x] Specify protocol compatibility, durable phase encoding, lock order and stop acknowledgments in implementation fixtures.
- [x] Exercise durable replacement phases and cleanup in transaction.rs and host-level post-go failure, rollback and occupied port in self_update.rs.
- [x] Implement durable recovery and atomic launcher persistence before managed activation.
- [x] Implement managed parent, restricted descriptor inheritance and graceful stop. Exercise manual races, parent loss, ordinary restart and two consecutive signed updates.
- [x] Verify live and cold queue recovery with an interrupted attempt, one queued message and no replay.
- [x] Extend scripts/test_install.py for existing installs, paths with spaces, opt-out, missing managers, repair and uninstall. Implement platform adapters.
- [ ] Validate isolated launchd and systemd user sessions including logout, login, deliberate stop and rollback before enabling registration by default.
- [x] Verify browser continuity and failure feedback with simulated host responses.
- [ ] Verify end-to-end browser recovery across a real managed login and register platform acceptance before publication.
