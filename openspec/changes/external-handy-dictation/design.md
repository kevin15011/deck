# File transcription on the Deck host

## One recording

The initiating browser checks host availability before asking for microphone access. Keep secure-context capture, the level meter, interruption handling, worklet flush, recording limits and cancellation during conversion. Submit one definitive WAV at stop. Preserve low-volume boundaries and internal pauses. Avoid forced cuts, phrase prompts and text stitching. Show recording duration and progress, then insert the final text once.

While recording, show an explicitly provisional rolling preview using short, overlapping WAV snapshots through the existing authenticated route. Default on with a per-browser switch in Handy settings explaining that audio reaches the host during recording and that extra model loads cost resources. Bound each snapshot to recent audio, start after about 3 s, adapt cadence to inference latency, never queue or overlap requests and suspend on error or slow execution. Replace the visible preview wholesale. Never write it to the draft or save it. Stop cancels provisional work. Only retry a final request after an explicit busy rejection before inference, with a short deadline to allow host cleanup. Cancel, navigation and unmount invalidate delayed callbacks. The public interface offers no reusable stream, so no claim of token streaming. Revisit the adapter when such an interface ships.

Bind the request to its starting session, navigation generation, selection and draft. An unchanged draft keeps both sides of the cursor including any selected text. Intervening edits survive and the result appends. Restore an appropriate caret after insertion. Never depend on desktop focus. A replaced job cannot affect any draft. Old phrase clients must receive a recoverable upgrade response rather than silently producing multiple submissions.

## Host contract

Keep existing authentication, origin guards and body limits on the configuration router. Resource setup must stay independent of native runner availability. Use the existing Settings tools surfaces and deep link the microphone setup action to Handy.

| Route under `/api/dictation` | Contract |
| --- | --- |
| GET root | Return a summary. Reconcile using bounded cached observations. Never start inference. |
| PUT `/settings` | Accept only `{enabled:boolean, selected:string|null}`. Null follows Handy. Validate a new explicit ID against downloaded models. Persist atomically in the managed directory independently of old settings. |
| POST `/refresh` | Force discovery and, when enabled, refresh the catalog. Return a summary. Coalesce or throttle bursts. |
| POST `/test` | Execute a bounded local synthetic WAV and return a summary. Empty text is valid for silence. Test establishes successful processing, not accuracy. |
| POST `/transcriptions` | Accept only bounded PCM16 mono 16 kHz WAV. Return `{ok:true,text,modelId,audioMs,elapsedMs}` with optional backend and timing data. |
| POST `/legacy/preview` | Inspect only known legacy objects and return `{bytes,items:[{name,bytes}],token}`. Hashing large assets is opt-in. |
| POST `/legacy/cleanup` | Accept only `{token}` from confirmed preview. Revalidate identities and ownership and return an updated preview. |

Use camelCase. Summary fields are `enabled`, `available`, `active`, `state`, `selected`, `models`, `platform` (macos, linux or wsl), `arch`, optional `path`, `source`, `version`, `checkedAt` (epoch ms), `code`, `legacyLanguage`, and `lastRun` with `modelId`, `audioMs`, `elapsedMs` and optional `backend`. Each model exposes `id`, `label`, `downloaded`, `downloading` and `languages` (language codes). No download URLs or private profile data. Error bodies use `{ok:false,code}` with stable `dictation-` prefixes. No raw process output. Provide effective path only within the existing trusted settings boundary.

State values are `disabled`, `missing`, `invalid`, `incompatible`, `dependencies`, `display`, `discovered`, `no-models`, `model-missing`, `unverified`, `verified`, `changed` and `error`. The code may refine a state. Available means an attempt is possible. A successful catalog permits Test and first use but never proves inference. Failures allow retry without falsely retaining verified status. Disabled users can discover a location without starting Handy.

## Trust and lifecycle

One host service owns the state machine, settings, bounded observations, execution and scratch lease. Separate discovery, protocol, process supervision and legacy data into narrow modules. Only platform discovery and environment handling vary. Preserve existing managed-root primitives, cross-process exclusion, disconnect ownership and shutdown waiting. Avoid making startup wait for an optional tool.

1. Resolve host-only `DECK_HANDY_CLI` as one absolute path (including spaces). Fail closed on invalid overrides. Otherwise inspect standard user and system macOS app bundles and known executable locations plus trusted absolute PATH entries. Support the Homebrew cask, DMG, packaged Linux executable and explicitly selected AppImage or extracted launcher. Reject unsafe executable or parent ownership, untrusted links, writable paths and relative entries. Account for the protected stock macOS Applications directory. Respect code signing, quarantine and Gatekeeper. Never run shell strings or accept a path via HTTP.
2. Default to disabled until the user enables the integration. Keep host-owned preference changes separate from Handy's settings. Check executable identity at use, including replacement at the same path. Coalesce catalog runs and expire observations promptly. Reconcile at daemon initialization, Settings, Refresh, preparation and after errors. Never launch continuously or load a model for passive status. Refresh changes apply to the next job.
3. Use a minimal environment including required home, runtime, graphics and local acceleration settings. On Linux and WSL consider the user's actual X11 or Wayland sockets, permissions and session variables. Let real CLI results establish usability. Never invent a display, start a desktop or import shell startup files.
4. Parse bounded JSON, tolerate extra fields and reject ambiguous or malformed records. Only pass a validated ID as a literal argument. Omit the flag for Handy's default. Show language metadata without claiming a per-call selection. Recommend Parakeet Ultra for Spanish when advertised. Other downloaded models including Canary and Parakeet remain choices based on their reported language capabilities.
5. Snapshot the chosen executable and preference for each operation. Check the identity again before launch. Protect the 10 MiB input limit and bound stdout, stderr and execution duration. Use unique private scratch (0700 directory, 0600 file), direct argv, a process group and cancellation-aware reaping. Never log user audio, prior draft, transcript or provider output. Clean owned scratch on all paths and recover abandoned files under the lease. Client mistakes and cancellation do not invalidate a working provider.

## Migration and rollout

Keep verified journal semantics, including cleanup resumption and source revalidation. New Deck 1 imports must explicitly retain old dictation data and preserve compatible language evidence. Separate the historical verifier from runtime so checking receipts cannot start Handy, materialize an engine or delete source data. Retain external tools, ambiguous assets and settings. Cleanup is voluntary, bound to the previewed managed root, file identities and known provenance. Reject links, extra hardlinks and replacements. A filename alone proves nothing. Store new preferences separately so rollback still finds old settings. Do not remove old assets during migration or startup.

Qualify the new provider with a fake executable, synthetic speech and isolated real tests. Preserve old code in the baseline commit for comparison. Land one functional cutover with matching host, browser, installer and test contracts. No runtime fallback. Keep release signing, update metadata, application assets and shared dependencies. Do not publish the build, restart the user's daemon or install Handy. Check the actual diff against the project limit before delivery.

## Operator-initiated setup amendment

The previous installation exclusion applies to unattended behavior. A user may explicitly confirm one installation from the local management surface. A separate local-only GET `/api/dictation/setup` returns `{canInstall:boolean,canOpen:boolean}`. The UI falls back to manual setup if unavailable. Both POST `/api/dictation/install` and POST `/api/dictation/open` require exactly `{"confirm":true}` and return `{"ok":true}` on success. These routes require the existing direct local management boundary. Never accept a package, command, path, environment or URL. Report only bounded errors and refresh discovery after each action.

Use existing trusted Homebrew in its platform prefix, its no-sudo guard, a user destination, no force or adoption, and a bounded supervised process. Recheck absence and permissions under exclusive operation ownership. Preserve quarantine and platform trust. An explicit app launch is independent of inference and never uses browser-supplied targets. Provide manual instructions if unsupported. The [released CLI](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/cli.rs) requires a downloaded model. Its [internal download command](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/commands/models.rs) is outside the public contract. Use the application for downloads and reconcile via the public model list on return, with manual refresh as fallback.

Passive setup reads must not take the dictation lease or invoke system validation tools. Revalidate identity and trust on each explicit action. Opening the application preserves verification while the inputs remain unchanged. Closing Settings must not abort a confirmed installation. Browser disconnect, revocation, shutdown and timeout require bounded cleanup, with a grace period for the installer to unwind. Discard installer output without logging it.
