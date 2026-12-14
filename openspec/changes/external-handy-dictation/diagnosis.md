# Evidence before implementation

## What changes for a recording

At `55246b7f`, the [worklet](../../../frontend/public/dictation-worklet.js) captures the client microphone. The browser buffers at most 300 seconds or 16 million source samples, whichever comes first. The phrase detector uses 20 ms RMS windows above 0.008, a minimum 1.5 s voice span, a 700 ms pause and 200 ms padding. It can force a cut after 20 seconds without overlap. The next phrase can start inside a word. Joining the longest matching run of three or more words can discard an intentional repetition and replace punctuation. The stream serializes requests, sends the last 192 characters as context and can retry the full clip after failures. These are source-level failure modes. Their frequency in actual speech is unknown.

The host validates WAV, serializes work across hosts sharing an artifact root, holds the lease through cancellation and reaping, and recovers abandoned scratch. Summary and migration operations can materialize assets or alter the legacy store. The model download also influences restart readiness. Removing only the executable resolver would break several independent responsibilities.

## Upstream evidence

[Handy 0.10.3](https://github.com/cjpais/Handy/releases/tag/v0.10.3) was the latest stable release observed on 2026-12-14. The [0.10.2 CLI](https://github.com/cjpais/Handy/blob/v0.10.2/src-tauri/src/cli.rs) and [0.10.3 CLI](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/cli.rs) expose file and model flags without a promised versioned JSON schema. Probe capabilities. The [one-shot implementation](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/lib.rs#L465-L650) starts a separate process and loads the engine for each file. Repeating the same input is a benchmark facility. There is no public session handle for sending the next clip. The desktop cancel action targets a different operation.

The [model array](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/managers/model.rs#L44-L64) has opaque IDs, local download state and language metadata. It has no selected flag. The CLI's device list is human-readable. Model loading uses persisted settings unless overridden. The result contains text, model, requested device, nullable backend, audio duration and load and inference timings. An empty transcript can be valid. Exit 2 covers usage, input or selection errors. Exit 1 includes model load and inference failures. Signals, malformed output and startup failures need separate handling.

The batch path bypasses the recorder, desktop history insertion and paste. It still initializes settings and logging. Model discovery may reconcile stale selections inside Handy. Avoid recording stdout or arbitrary diagnostics in Deck. [Long-input handling](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/managers/transcription/policy.rs) depends on model capabilities. The CLI supplies only final text. Language and translation follow Handy settings. A model advertising streaming does not imply partial output from the file command.

[Handy](https://github.com/cjpais/Handy/blob/v0.10.3/LICENSE) and [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp/blob/v0.6.0/LICENSE) are MIT licensed. Model licenses remain separate. Direct engine integration would require locating weights and managing an additional binary or library ABI. Deck will redistribute neither weights nor engine.

## Qualification matrix

| Environment | Evidence required | Initial evidence |
| --- | --- | --- |
| macOS arm64 | Signed bundle, cask, DMG, user and custom paths, minimal daemon PATH, restart, observed backend | Local Apple Silicon host, no Handy found in standard locations |
| GNU/Linux x86_64 | Native package, AppImage and extraction, missing libraries, CPU and observed Vulkan, X11 and Wayland user service | Release matrix and upstream source |
| WSL2 x86_64 | Real WSLg sockets and daemon identity, termination and restart, Windows sign-in, offline run | Operator's historical CPU measurements only |
| Linux or WSL without graphics | Actionable error, unrelated features remain available, retry after session recovery | GTK requirement confirmed in source, limitation accepted |
| Mobile and paired browser | Secure client capture, session isolation, navigation, concurrent edits, no submission | Prior script uses synthetic audio and a resized viewport |

Deck's release targets are Apple Silicon and GNU/Linux x86_64. Native Windows interop and Intel macOS releases are outside this matrix. No Linux display number, GPU availability or desktop login survives a restart by assumption.

## Measurements to preserve

The local 49,097,552-byte macOS binary contains an exact 8,004,536-byte copy of the Metal executable and a 1,078-byte license. The installed 574,041,195-byte model matches the legacy SHA-256. These are inputs to a comparison. A final binary delta requires comparable builds. The [historical WSL experiment](../../../docs/sprints/dictation-latency.md) and the operator's separate 39.13 s, 93.86 s and 8.18 s three-clip totals used different protocols. Do not pool them or extrapolate to this Mac.
