# Standalone update discovery verification

## Candidate and scope

The source base is `71add00f` (v2.4.0). The review and full run used implementation diff `82987a594cb70976fa433be38510619e725ef687` (Git blob hash of the binary diff from HEAD plus the new host environment helper). The independent rerun used tree `c36cd140d378f2a63a3383c6bcc3d8df2daf1460` on the same base. The remaining changes are OpenSpec completion records only.

## Local checks on Apple Silicon

| Command or check | Scope and result | Duration |
| --- | --- | --- |
| `cargo test --offline --locked -p deck2` | Full project Rust gate passed with 13 ignored and no failures. The output includes two nested child runs. | 226.87 s |
| `cargo test --offline --locked -p deck2 --lib updater::` | Independent rerun of 4 publisher, configuration and signed release checks passed. | 1.25 s |
| `cargo test --offline --locked -p deck2 --test self_update --test standalone_startup` | Independent rerun of 8 daemon lifecycle and update checks passed. | 23.07 s |
| Disposable host probes against the same debug executable | All 5 rejected manual checks with HTTP 409, reported unconfigured and made no connections to the local proxy or feed listener. | 1.86 s |

The project gate used a shared Cargo target, four Rust test threads, Bash, a short private temporary path and the CI opt-out. The updater fixtures selectively removed inherited settings for their children. The extra probes covered disabled defaults, an invalid disable value, a URL without a key, an invalid key and a malformed endpoint.

## Regression evidence

The local update verification requirements and the original manual activation contract supply the expected results.

- `standalone_source_build_checks_official_feed_at_startup` protects automatic metadata discovery without a UI visit. The unmodified CLI reported no feed. A source build without overrides now reports a configured feed and requests the official host through a loopback proxy. This case skips builds with explicit compile-time settings.
- `disabled_host_never_contacts_feed_on_startup_or_manual_check` protects the operator opt-out. Before the change a valid feed remained enabled despite the switch. A configured status, successful manual request or connection at the loopback listener now fails the test.
- `only_standalone_without_overrides_gets_official_trust` protects endpoint and trust selection. Embedded defaults, custom URL without a key, key-only and fully explicit configurations must remain distinct. The official pin was also verified independently with OpenSSL against the detached v2.4.0 manifests for both release targets.
- `runtime_settings_override_build_settings_and_invalid_values_fail_closed` protects field precedence and rejection of invalid settings. A parser previously accepted an endpoint with excess slashes. Silent repair or fallback on invalid input now fails the test.
- Existing signed loopback and restart tests protect digest and signature rejection, explicit staging, busy-session handling, rollback and single dispatch after restart. No installation was attempted on the live host.

## Review and limits

Independent review of the supplied source excerpts found no blocking issue. Follow-up inspection confirmed the sole standalone entry point, the explicit library path and a loopback feed, proxy or opt-out for every updater fixture. Static checks parsed the 74 changed JavaScript launch scripts and 11 Python files, checked helper imports and verified that the helper overrides inherited settings without mutating its input. The browser scenarios were not each run. Linux execution and an actual upgrade of a development installation remain untested here.
