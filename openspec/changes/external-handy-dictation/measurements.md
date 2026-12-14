# Measuring local dictation

## Apple M1 Pro baseline

Real CLI runs on macOS 26.2 arm64 used the pre-change arguments from `55246b7f`, eight threads, the Metal executable and the verified 574,041,195-byte Deck model. The 24 unique WAVs were each processed three times. All 72 trials exited successfully. Six included the full-context retry for repeated phrases.

| Clean synthetic audio | Median elapsed seconds, passes 2 and 3 | Word error rate |
| --- | ---: | ---: |
| 2 s | 0.736 | 275.00% |
| 5 s | 0.587 | 0% |
| 10 s | 0.764 | 0% |
| 20 s | 1.135 | 0% |
| 30 s | 1.579 | 0% |
| 60 s | 2.678 | 2.99% |
| 120 s | 4.861 | 11.68% |
| 280 s | 10.936 | 16.16% |

Each row pools four launches, two per language. Every invocation starts a new process. The first launch took 14.609 s on a two-second Spanish recording with uncontrolled cache state. Across the whole corpus, median process CPU time was 0.416 s and maximum child RSS was 803.88 MiB. Word errors divided by reference words totaled 11.51%, excluding silence. Insertions can drive this measure above 100% on short inputs. The first Spanish clip had nine extra words for a two-word reference. All three silent inputs returned a spurious word.

Voices were Paulina (Mexican Spanish) and Samantha (US English) at 175 words per minute. The corpus includes pauses, seeded additive noise, intentional repeats, silence and mixed technical vocabulary. No user recordings or Colombian voice samples were used. Audio was 16 kHz mono PCM16. Synthetic speech and artificial noise limit generalization. No browser, upload, verification, rendering or stop-to-draft time is included.

Local evidence is under `target/handy-benchmark/` in the current worktree. The manifest SHA-256 is `dce2cbec345aba4141a2b6cb244729b87bc32434d5a8c286e60179e3c33050cd`. The run directory `run-1797288110946335000` holds the raw trial data, model and executable digests and summary. Use the same WAV hashes in each comparison. Keep the archived baseline independent of production build inputs.

## Matched external CLI comparison

The signed and notarized [macOS arm64 release](https://github.com/cjpais/Handy/releases/tag/v0.10.3) ran outside Applications with a disposable profile. Its catalog had 83 entries. The only local model in that profile was Parakeet Ultra Q8, SHA-256 `007a59761e9258779f189df396b50d12b83bb5b79e66df4b955c230d2f2a0a59`, 740,363,168 bytes. This costs 166,321,973 more bytes of model storage than the old model. No Whisper model was needed in Handy. This test sandbox denied networking and microphone capture and allowed local compiler caches. Production Deck does not sandbox Handy. Trust the installed application before enabling it.

The second series used one fresh process per file, one inference per process, the same manifest and all 72 trial keys. The old CLI received the recording language. Handy used automatic detection, the default accelerator and reported Metal (MTL0). The numbers below include process launch and exit. WER is normalized word edit distance divided by reference length. It does not measure punctuation.

| Clean duration | Legacy median ms | Handy median ms | Handy WER | Handy median inference ms |
| --- | ---: | ---: | ---: | ---: |
| 2 s | 736 | 366 | 0% | 80.5 |
| 5 s | 587 | 406 | 0% | 106 |
| 10 s | 764 | 485 | 0% | 197 |
| 20 s | 1,135 | 612 | 0% | 327.5 |
| 30 s | 1,579 | 821 | 0% | 468 |
| 60 s | 2,678 | 1,318 | 0.30% | 1,028.5 |
| 120 s | 4,861 | 2,249 | 0.29% | 1,954.5 |
| 280 s | 10,936 | 4,762 | 0.88% | 4,438.5 |

Across all 72 trials the median fell from 1,135 to 543 ms (52%). Median child CPU time **rose** from 416 to 704 ms. Peak child RSS fell from 803.88 to 312.34 MiB. RSS excludes GPU allocations and helper services. Median Handy model loading took 88.5 ms, inference 265.5 ms and residual work 192.38 ms. Residual work includes startup, initialization and exit. Those phases were not separately observable. Medians do not add. Aggregate WER fell from 11.51% to 0.577% on this corpus. All three Handy silence results were empty. Both systems scored zero word errors on the mixed, repeated and noisy samples. The English pause sample regressed from 0% to 2.56% with Handy. No other model was installed for a matched test. Canary, other Parakeet variants and human accents require separate listening tests.

### Startup can dominate

The first measured Handy invocation took 894 ms after a separate probe. This is not a controlled cold boot. With Metal caches blocked, a separate experiment measured 21.97 s to discover models and 43.661 s median wall time for a process repeating one clip three times. The repeated runs share a model and return one text, so these observations are excluded from the paired table. With compiler caches available, discovery took 14.508 s initially and 175 ms on the next call. This motivated a 60 s probe timeout and reuse of successful catalogs. A slow preview cannot justify queuing additional work.

The data are in `handy103/cache-run-1797289981988070000` under the local evidence directory. The pre-preview browser candidate (`f692cc23` binary SHA-256 prefix) ran three isolated end-to-end tests with the 5 s Spanish sample in Chromium. Web Audio replaced the physical microphone. The actual worklet, browser client, authenticated Deck host, local Handy process and Metal inference ran. Stop to draft took 573, 580 and 578 ms. The host reported 385, 392 and 389 ms. Start to draft took 6,101, 6,104 and 6,095 ms including padding. None of these results establish a subsecond guarantee.

## Repeating the opt-in check

Use a dedicated, trusted launcher that sets up a disposable Handy profile with an already downloaded local model. The test host explicitly replaces HOME and XDG roots with an empty temporary directory. A normal executable inheriting those defaults cannot see models in the operator's account. Configure profile isolation in the launcher and pass arguments unchanged. Never point the launcher at a personal profile. Set `DECK2_TEST_HANDY_CLI` to the absolute launcher path and `DECK2_TEST_HANDY_MODEL` to a local ID returned by that launcher's JSON catalog. On macOS set `DECK2_TEST_HANDY_APP` to a signed test bundle for a separate disabled discovery check in a temporary user Applications directory (fixture added in `7c44441`). Optionally set `DECK2_TEST_HANDY_WAV` to an authorized synthetic 10–20 second 16 kHz mono PCM16 WAV with early speech for the real browser check. Run `node scripts/dictation-native.cjs target/debug/deck`. Inspect timing and success in `target/dictation-native/result.json`. Ordinary CI needs neither model nor real provider.

## Browser with live preview enabled

The assembled source tree `b6a33b43` (commit `40c5aa4b`, debug binary SHA-256 `75afd6bab6ceaeeaa0864fef68c34a76c7b9c06a2fa53284c783cb571b721a71`) used `es10.wav` in the isolated browser check above. Each trial restarted Deck after qualifying silence. Each made three provisional requests and one final full recording. The browser displayed provisional text before the sample ended, preserved both sides of the insertion and did not dispatch a message. No host WAV remained after success.

| Trial | First preview from click | Stop to draft | Final host processing | Click to draft |
| --- | ---: | ---: | ---: | ---: |
| 1 | 3,960 ms | 736 ms | 455 ms | 11,263 ms |
| 2 | 3,966 ms | 733 ms | 452 ms | 11,245 ms |
| 3 | 3,953 ms | 1,109 ms | 837 ms | 11,626 ms |

Median first preview was 3.96 s and median Stop to draft was 736 ms. One run exceeded one second. This is rolling recognition with a fresh process per result. It is neither token streaming nor a latency guarantee. The browser starts at three seconds of captured samples, uses at most eight recent seconds, waits at least two seconds after each result and suspends previews after five seconds without a result. The final pass uses the full WAV. The benchmark used loopback networking, Chromium and a synthetic media stream. Real phone uplink, battery, physical speech and contention across devices were not measured. JSON results are under `target/handy-checks/live-{1,2,3}/result.json`.

## Distribution

The existing local release binary reports `f50088d1`, a different revision from source baseline `55246b7f`. On final product commit `d778f03c`, `cargo build --locked -p deck2 --release --bin deck` took 84.43 s with cached dependencies. The Apple Silicon executable was 40,346,816 bytes compared with the existing 49,097,552 bytes, down 8,750,736 bytes (17.82%). The exact 8,004,536-byte Metal payload was present in the previous binary and absent from the new one. Other changes between the revisions may affect size. There was no matched old build timing, so no time saving is attributed to this change.

The final optimized binary passed signed bundle discovery, silence and live checks in 16.88 s. The first preview arrived at 4,486 ms with three provisional requests. Stop to draft took 734 ms including 468 ms on the host. Click to draft took 11,303 ms. This single release trial is separate from the repeated debug trials above. Its record is `target/handy-checks/close-native/result.json`. The fixture application, archive, test weights, temporary Bun executable and test release binaries were discarded after inspection. Logs and synthetic test evidence remain locally. The installed binary and `dist/deck2` were never replaced.
