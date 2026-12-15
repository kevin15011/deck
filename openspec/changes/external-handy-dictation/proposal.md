# Delegate local speech recognition to Handy

**Accepted on 2026-12-14.** Use Handy's file CLI as the only recognition provider. The operator accepted that Linux and WSL hosts without accessible graphics may lose dictation. Keep all other Deck features available. Maintaining a second recognition path or provisioning a virtual display would add dependencies and support obligations. Waiting for upstream to remove GTK would postpone retirement indefinitely.

## Why this affects remote clients

A phone can record a message while Deck runs on a server. Today the host can process that recording without a display. In [Handy v0.10.3](https://github.com/cjpais/Handy/releases/tag/v0.10.3), [file mode](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/lib.rs#L979-L1016) skips desktop capture but still creates the Tauri event loop. [The pinned Linux backend](https://github.com/cjpais/tao/blob/c3bee28c1d446d95f08c95c3b6f8d4bde052b876/src/platform_impl/linux/event_loop.rs#L214-L246) initializes GTK and opens a display. [Upstream describes the CLI as a debugging interface](https://github.com/cjpais/Handy/issues/2034). A successful interactive shell invocation cannot establish that the daemon can use the same display after a restart.

For Linux and WSL2, verify the real command in the daemon's environment. Explain an inaccessible display and offer a retry after a graphical session becomes available. Never assume a display number, install a virtual display, import the shell environment wholesale, or pass recordings across the Windows interop boundary. Revisit the decision when a released CLI can list models and transcribe in isolation with no graphical sockets.

## Scope

Work in the existing worktree on `investigate/architect-acp-rejection` from `55246b7f`, which includes upstream main `f75fecd6`. Preserve the branch's macOS, remote access, restart, queue and composer behavior. Deck currently publishes macOS arm64 and GNU/Linux x86_64 artifacts in [the release workflow](../../../.github/workflows/release.yml).

- Keep browser recording, level feedback, cancellation and draft insertion on the initiating client. Keep typed text, selection, session isolation and the 256 KiB send limit. Never submit a transcription automatically.
- Retain authenticated host validation, private temporary audio, bounded subprocess execution, cancellation on disconnect, crash recovery and shutdown coordination. Only the host runs Handy. A failed check must leave every other Deck operation available.
- Integrate discovery, external changes, configuration, recovery and real transcription evidence into Settings → Tools. Use installed models advertised by the [public CLI](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/cli.rs). Allow a local operator to confirm a user-scoped Handy installation with existing Homebrew. Leave updates, model management and accelerator preferences with Handy and the operator.
- Retire the bundled engine, downloader, model APIs and build machinery after qualifying the replacement. Preserve compatible preferences and Deck 1 import verification, including interrupted migrations. Require explicit opt-in and proof of ownership for legacy cleanup.

## Live feedback amendment

Provide provisional words while the client records when a supported Handy operation makes this feasible. Keep the browser as audio source. The public CLI and the signed release's help expose file results only. A 5 s synthetic browser trial reached the draft in 573–580 ms after Stop on Apple Silicon. This makes occasional short previews practical on this hardware. Model startup on slower hosts still requires a backoff.

## Evidence required for adoption

Complete the source audit, design, behavioral specifications and implementation plan before changing runtime code. Establish the baseline using identical authorized audio where available. Separate measurements from historical results and missing evidence. Check real model loading, latency, accuracy, resource use and privacy independently of hermetic CI. Record platform, architecture, session conditions and whether each result comes from execution, simulation or source analysis.

Require focused regression checks, macOS and Linux CI coverage, browser and migration scenarios, protected-boundary rechecks and independent review. Keep the existing installation untouched. Publishing and merging are outside this change.
