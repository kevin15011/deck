## ADDED Requirements

### Requirement: Client-owned recording
Deck SHALL capture the initiating browser's microphone in a secure context, provide level, stop and cancel controls and submit bounded mono 16 kHz PCM16 WAV to the authenticated host. The host SHALL use only the external Handy file interface for recognition.

#### Scenario: Remote capture and deliberate repetition
- **GIVEN** a paired mobile browser recording mixed Spanish and English with a repeated sentence across a twenty-second boundary
- **WHEN** the user stops
- **THEN** Deck flushes the worklet, submits the recording once and preserves the provider's punctuation and repeated words
- **AND** neither host audio capture, desktop input automation, clipboard nor foreground focus is required

#### Scenario: Provisional feedback while recording
- **WHEN** previews are enabled and audio continues arriving
- **THEN** show provisional results from bounded recent audio, at most one request in flight with no backlog
- **AND** replace provisional text without writing to any draft and drop it on stop, cancellation or navigation
- **AND** slow or failed previews never prevent submitting the full recording on Stop

#### Scenario: Draft changes during recognition
- **WHEN** a result arrives for the active job
- **THEN** insert once at the saved position without dropping selected text, or append after intervening edits
- **AND** preserve the entire draft even when it exceeds the UTF-8 send limit and never submit it

#### Scenario: A late result belongs to another job
- **WHEN** the client cancels, navigates to another session or unmounts before completion
- **THEN** invalidate the original job, stop capture, abort pending work and discard late results

### Requirement: Evidence-based tool state
Settings → Tools SHALL distinguish discovery, configuration, local model availability, verified inference and failures. Discovery SHALL use public interfaces and external preferences without editing Handy's private state.

#### Scenario: A listed model has no local weights
- **WHEN** the executable returns only catalog entries or in-progress downloads
- **THEN** guide the operator to install a model in Handy and prevent selecting an unavailable entry
- **AND** never claim that a catalog response proves successful inference

#### Scenario: Use the external selection
- **WHEN** no Deck override exists
- **THEN** omit the model argument, honor Handy's choice on each invocation and identify the model returned by a successful result as last observed
- **AND** report unknown language, version or accelerator evidence honestly

#### Scenario: External changes
- **WHEN** the application moves, changes or disappears, or a model is installed, replaced or removed
- **THEN** reconcile on startup, Settings access, manual refresh, preparation and error recovery with bounded work
- **AND** invalidate stale evidence without interrupting a running job or silently picking a different explicit model

#### Scenario: Disabled or broken provider
- **WHEN** the integration is disabled or cannot run because of trust, configuration, missing dependencies, CLI incompatibility, inaccessible graphics or inference failure
- **THEN** offer a specific recovery action and leave the composer, queue, runners, other tools and restart operational
- **AND** disabling Deck integration leaves standalone Handy and its models intact

### Requirement: Private bounded execution
Deck SHALL validate its executable and audio, isolate jobs, limit output, time and concurrency, and keep recordings and transcripts out of diagnostics. It SHALL never install software automatically, request privilege escalation or send audio to an external service.

#### Scenario: Invalid or untrusted input
- **WHEN** a client attempts to supply a command, arbitrary host path, malformed audio, oversized body or unknown model
- **THEN** reject the unsafe request before running inference

#### Scenario: Cancellation, timeout and restart
- **WHEN** a request disconnects, a child hangs, output exceeds the limit or Deck shuts down
- **THEN** cancel the owned process group, reap the child and clean private scratch before releasing the job lease
- **AND** on restart recover only abandoned owned scratch and never replay recordings

#### Scenario: Two clients share the host
- **WHEN** two authorized clients submit audio concurrently
- **THEN** bound contention without mixing results, leaking prior text or blocking unrelated requests

### Requirement: Preserve existing installations
Deck SHALL ship independently of any recognition engine or model. It SHALL preserve migration verification and offer voluntary reclamation of proven legacy artifacts.

#### Scenario: A verified Deck 1 cleanup resumes
- **WHEN** upgrading or restarting with an existing receipt
- **THEN** honor the original verified scope and source checks without requiring Handy or a Whisper runtime
- **AND** retain unverified input after an interrupted import or patch

#### Scenario: A new import contains dictation data
- **WHEN** previewing and applying the import
- **THEN** retain compatible preferences and protect obsolete model files from implicit deletion, including deletion through a parent directory
- **AND** never reinterpret a legacy model ID as an external Handy selection

#### Scenario: An operator chooses cleanup
- **WHEN** the operator confirms a preview of reclaimable bytes
- **THEN** revalidate file identity and ownership and preserve changed, linked, unknown, independently installed and recovery-critical files

#### Scenario: Clean build
- **WHEN** building or starting a supported Deck target without Handy, Whisper, a model or a graphical display
- **THEN** Deck builds and starts without downloading, bundling, extracting or updating recognition assets

### Requirement: Explicit local setup
Deck SHALL offer a narrowly scoped local action for installing Handy in a user directory with a trusted existing Homebrew capable of refusing elevation. Only Handy SHALL download and manage models.

#### Scenario: Confirm installation on an eligible host
- **WHEN** a local manager confirms Install Handy
- **THEN** recheck eligibility and run only the official Handy cask with elevation, updates and cleanup disabled
- **AND** rediscover the result without enabling dictation, selecting a model or claiming verification

#### Scenario: Unsafe, remote or stale request
- **WHEN** a request lacks local management authority or confirmation, supplies extra arguments, conflicts with another operation, or an installation or override already exists
- **THEN** reject the installation without launching a package manager
- **AND** keep manual instructions available when the automatic action cannot be used

#### Scenario: Obtain a local model
- **WHEN** the local operator chooses Open Handy
- **THEN** launch only the trusted discovered application where supported and explain how to obtain Parakeet Ultra in Handy
- **AND** refresh on return to the panel, respecting disabled integration and existing choices

#### Scenario: Concurrent use and recovery
- **WHEN** an operator checks available actions or opens an unchanged Handy installation
- **THEN** passive checks do not block an audio job and opening preserves current verification until inputs change
- **AND** closing Settings after confirmation neither aborts nor repeats the install request
- **AND** on revocation, disconnect, timeout or shutdown, let the installer unwind within a bounded deadline
