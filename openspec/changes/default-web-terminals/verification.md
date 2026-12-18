# Web Terminal verification

The candidate on `e17edade` has tracked diff hash `0ff4997f` from `git diff --binary HEAD | git hash-object --stdin`. The focused checks follow AGENTS.md and the macOS setup in .github/workflows/ci.yml. No live device settings changed.

- The implementer observed both new preference tests fail on the old loader in 26.7 seconds. They check first use, explicit choices across reloads and rejection of unavailable or invalid configuration.
- Lead ran `SHELL=/bin/sh cargo test --locked -p deck2 --lib -- terminal:: remote_access:: --test-threads=4` with a canonical temporary directory. All 53 checks passed in 55.82 seconds including compilation. They cover local access, paired Serve access, revocation, remote management denial, Funnel denial and confirmation before closing busy terminals.
- With a temporary home and `SHELL=/bin/zsh`, the rebuilt test binary passed all five checks matching `terminal_preference verified_serve_terminal config_and_transport_are_guarded production_websocket_resizes` in 0.59 seconds. The WebSocket check opens a terminal without activating the setting.
- Serial runs with `/bin/zsh` and the same temporary home timed out in the same four tests on the unmodified base and candidate. These involve foreground work, restart, revocation with pending output and backpressure. Each run took 33.33 seconds. All four timeouts recurred on the rebuilt candidate with an empty `.zshrc` in a fresh temporary home (32.25 seconds). The cause remains unresolved.
- `git diff --check` passed. The full pre-publication suite and live-device testing remain outside this focused verification.

## Independent review

Quality reviewed the host loader, local management, verified Serve pairing, WebSocket authorization and revocation. It found no blockers. Lead matched the reviewed source to the three test manifest entries and the diff hash above. The reviewer used static inspection and Lead executed the tests.

The loader still follows a valid symlink to a regular preference file in the private host state directory. Rejecting all such links would change support for existing preferences. The review also suggested direct HTTP checks for invalid configuration and remote denial after a saved opt-out. Current tests exercise these conditions at the manager layer and verify the shared access checks separately.
