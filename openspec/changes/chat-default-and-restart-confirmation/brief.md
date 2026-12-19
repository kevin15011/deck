Default to compact conversation width on missing, invalid or inaccessible storage. Persist width on user selection and preserve saved full or compact widths, including values automatically written by previous builds where preference provenance is unknowable. Preference tests reproduced the old fallback then passed. Apply Fast owns explicit Restart Deck confirmation and focused verification on an isolated host (4bfb0a05-25fc-40a4-98d9-c3975b39c934). Combined verification and packaging pending.

Application settings delta: match Deck 1's user-initiated device web app installation, including native browser prompt, manual platform guidance and installed standalone state. Preserve the separate restart confirmation. Apply Fast owns the install slice (a5ee2f08-f05b-4537-9687-5f0ce6921778). Verify both controls together before publication.

Restart confirmation adopted from attempt 1, event 32748. Disposable host browser verified Cancel/Escape without POST, focus restoration, stale and busy eligibility, single POST, reconnect and authentication. Combined release awaits the Install Deck candidate.

Published the combined release after verifying both installed paths and embedded assets. Install Deck adopted at event 32982. Frontend suite: 110 passed. Full Rust coverage passed with the flaky runner-reselection test run separately after its parallel failure. The packaged restart browser scenario passed on a disposable host. Install verification used simulated native events and covered dismissal, rejection, platform fallback and installed state.

## Browser installation follow-up

In Application settings, offer direct installation when supported. Expose useful repeatable options for Firefox and Zen, including an explicit macOS Internet Location download. A shortcut contains only the browser origin and root path. Do not copy capabilities or imply a shortcut installed a web app. Keep the restart flow and the remembered-device choice separate.

### Browser installation verification on macOS

Source candidate on 7971c2b5, build inputs SHA-256 f1df5bd8710bf8fed6e3b68b79ba8a80bbbc0038430e1d534af4294eefbebe1c. Investigation, Apply Fast and Apply Deep completed on the installed host. The integrated UI retains a one-use browser prompt across startup, tries the browser install API when available, and offers platform-specific options independently of either API.

- Reproduced the lost early prompt and missing settings search result in Chromium (2 failures, 7.92 s). The button must call the captured event once, expose options on dismissal or failure, and accept a new event. A macOS shortcut must resolve only to the origin root, including when the launch URL contains a fragment, and must reject credentials.
- `bun test frontend/src/settings-search.test.tsx frontend/src/install-shortcut.test.ts -t 'Install Deck|searches settings across|macDeckShortcut'` passed 9 in 4.35 s. `bun run typecheck` passed in 4.89 s, `bun run build` in 0.58 s and `bun test frontend/src` passed 286 in 35.00 s.
- Isolated Zen 1.23.4b headless profile with a bundled component (19.09 s) reported Firefox 158, no native install API or event support, and working open/close controls with the shortcut available. A Firefox 146.0.1 download passed the macOS plutil URL check (5.02 s). Simulated navigator.install success, rejection and standalone state passed in Chromium (4.85 s).
- Disposable host based on scripts/application-restart.cjs using target/debug/deck (9.31 s). Chrome 159 and Firefox 146 both downloaded valid root-only shortcuts from the embedded Settings UI. Chrome identified the private profile as ineligible. With a normal disposable Chrome profile the real beforeinstallprompt event arrived, the Install action appeared and Chrome reported zero installability errors (4.65 s). No system app was installed. Edge and mobile were not exercised live.
