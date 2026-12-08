# Dictation latency on Ryzen 5 5600U with WSL2

Baseline source `4718bf51`, Windows Subsystem for Linux 2, six physical cores with SMT, 15 GiB RAM, CPU inference. Both trials used whisper.cpp v1.9.5 (`d1be6fde11ac6e0407606b4e42fe72d34add8037`), Deck's selected 574,041,195-byte `ggml-large-v3-turbo-q5_0.bin` model, Spanish, six threads, and greedy decoding.

## Method

The input was one Spanish passage rendered locally with eSpeak NG 1.51 (`-v es -s 148`), converted to mono PCM16 at 16 kHz, and cut to 5, 15, and 40 seconds. The original speech ran 36.29 seconds, so the longest clip included 3.71 seconds of trailing silence. The two trials for each length used identical WAV bytes.

- Cold launch mimicked the current engine path. Start a fresh whisper-cli process when the WAV is ready, then measure until it exits with a valid JSON transcript. The OS page cache was left in its normal state.
- Preload launched the same engine at simulated recording start with `-f -`. It loaded the model while waiting for audio on a private pipe. At simulated stop, the benchmark wrote the complete WAV and closed stdin. Timing ended when the engine exited with valid JSON. This estimates the effect of moving load off the stop path, without changing the decoder or running a listener.

The CLI arguments were `-l es -t 6 -bs 1 -bo 1 -nt -mc 0 -sns -oj -of <output>`, plus the model and input arguments. Dropping `-np` enabled the engine's `whisper_print_timings` output. Only one measured engine ran at a time. The Whisper total for a preloaded process also includes the wait for stdin. The wall clock column uses simulated stop as its start.

This is an engine stop-to-text benchmark. Browser PCM processing, upload, Deck model verification, and rendering are outside its timing boundary. Synthetic speech controls the input across trials and provides no human-speech accuracy estimate. Background WSL load varied during the run. In particular, codebase indexing overlapped part of the 40-second cold trial.

## Cold-launch stage timings

| Clip | Model load | Encode | Whisper total | Load share |
| ---: | ---: | ---: | ---: | ---: |
| 5 s | 1.139 s | 61.996 s | 67.615 s | 1.68% |
| 15 s | 0.760 s | 48.717 s | 50.598 s | 1.50% |
| 40 s | 0.708 s | 134.428 s | 154.495 s | 0.46% |

The 5-second clip also completed a separate cold run in 49.99 s with Deck's exact flags, including `-np`. That run had no stage timing output. Even this clip crossed Deck's 60-second process deadline in one raw CLI trial.

## Preload comparison

| Clip | Cold stop-to-text | Preloaded stop-to-text | Observed reduction |
| ---: | ---: | ---: | ---: |
| 5 s | 67.877 s | 51.348 s | 16.529 s |
| 15 s | 50.864 s | 50.583 s | 0.281 s |
| 40 s | 154.786 s | 96.262 s | 58.524 s |

Encoding alone was 12.09 s faster in the 5-second preloaded trial. On the 40-second clip, encoding was 40.40 s faster and decoding was 16.67 s faster. Both changes happened after the WAV arrived, and the cold 40-second trial overlapped with background indexing. The 15-second comparison had the closest encoding times and a 0.28 s wall-clock difference. All three pairs produced identical transcripts for their respective fixtures.

The largest observed cold model load was 1.14 s. The results show that preloading moves that stage off the stop path, but do not establish a repeatable stop-to-text improvement above the observed CPU variance. The performance gate leaves warm-engine integration and phrase streaming outside this change. The table measures a local engine experiment and cannot establish any browser-level speedup.

All six measured Whisper processes exited and were reaped, leaving 0 KiB of Whisper process RSS between clips. The largest sampled high-water mark during inference was 743,516 KiB (726.1 MiB) in the 40-second preload trial. The sampler missed the first timed cold trial, so that high-water mark is the largest observed sample. At the end of the paired benchmark the process table contained no `whisper-cli` process.

## Runtime distribution

Deck 2 releases target GNU/Linux x86-64, including a Linux host under WSL. Settings discovers an external `whisper-cli` from the host and probes its flags, caching the result against executable metadata. Deck's dictation store downloads and verifies the model. The external CLI has no Deck-managed install, update, or uninstall flow in this baseline.

The measurement-only change adds no installation step. Existing setups keep using their external CLI and selected model. Fresh setups use a compatible external CLI and the existing model setup in Settings.

## Baseline verification

The commands below ran against runtime source `4718bf51` (tree `a37bdc073674da8492aac3e7fb5b788f69f32bfb`). CI lists the frontend and Rust checks. The assignment specifies the focused dictation filter, the serial full run, and the packaged scripts.

| Command | Scope | Result | Wall time |
| --- | --- | --- | ---: |
| `bun run typecheck` | Frontend | Passed | 14.82 s |
| `bun test frontend/src` | Frontend | 189 passed | 20.23 s |
| `bun run build` | Frontend assets | Passed | 0.44 s |
| `cargo test --locked -p deck2 --lib dictation::` | Focused Rust dictation | 12 passed | 26.39 s |
| `cargo test --locked -p deck2 -- --test-threads=1` | Full Rust gate | 791 passed, 14 ignored | 457.51 s |
| `cargo check --locked -p deck2` | Host type check | Passed with five warnings | 13.07 s |
| `node scripts/dictation-browser.cjs target/debug/deck` | Packaged browser | Timed out waiting for the old `.connection` indicator | 27.06 s |
| `node scripts/dictation-compat.cjs target/debug/deck` | Packaged Deck 1 fixture | Failed its automatic Deck 1 model adoption assertion | 6.54 s |
| `node scripts/dictation-native.cjs target/debug/deck` | Packaged host with actual Whisper and model | Passed, 49.30 s host transcription time for a one-second silence fixture | 65.38 s |

The serial gate exceeded the project's five-minute suite budget. The two packaged script failures reproduced on the baseline binary. A disposable browser check waited for the authenticated workspace API and verified that the packaged dictation API reports a missing engine and model in an isolated setup and rejects an unsupported media type. That check passed in 6.18 s and covered the original browser script's initial API assertions.
