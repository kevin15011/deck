# Implementation and qualification

## 1. Establish the boundary

- [x] Audit the current engine, CLI, supported platforms, browser capture, migration, privacy, distribution and benchmark coverage.
- [x] Record the operator's Linux and WSL decision and preserve the current branch and worktree.
- [x] Record a reproducible pre-cutover baseline from synthetic recordings and note unavailable measurements.
- [x] Resolve trust and lifecycle decisions and publish the design and contract before implementation.

## 2. Prepare and verify the replacement

- [x] Implement host discovery, model projection, explicit preferences, external drift detection, bounded CLI execution and private audio cleanup. Test the provider boundary in isolation.
- [x] Separate Deck 1 import, historical receipt verification and voluntary cleanup from runtime model ownership. Test restart and changed or unsafe inputs.
- [x] Connect Settings → Agents & tools and the composer to the host contract. Preserve navigation, mobile access, draft and session behavior.
- [x] Exercise the replacement with a local fixture executable and browser capture. Distinguish this evidence from real model inference.
- [x] Qualify real file-mode execution and compare repeated identical WAVs and resource usage. Record platform and hardware gaps.
- [x] Verify live rolling previews, bounded scheduling, cancellation, final handover and disabled behavior on browser fixtures and real Handy.

## 3. Cut over without changing the active installation

- [x] Switch protected routes, startup, shutdown and restart handling. Drop downloader and obsolete model operations. Preserve other tools and shared dependencies.
- [x] Retire build, runtime, CI and packaging dependencies with corresponding replacement coverage. Update installation and migration guidance.
- [x] Check the no-engine build, support matrix and release metadata without publishing, replacing the active installation or touching external software.
- [x] Run affected and full checks per project policy. Re-execute protected cases independently, review the exact candidate, address findings and check diff size.
- [x] Record measurements, unverified claims, recovery guidance and commits.

## 4. External qualification

- [ ] Run the hosted Linux and macOS CI jobs. Record native Linux, WSLg, physical phone and reboot results before claiming field qualification. See [verification](verification.md).

## 5. Local setup amendment

- [x] Check the released CLI, catalog and official cask for supported installation and download actions.
- [x] Gate setup, installation and launch behind direct local management with fixed inputs and bounded execution.
- [x] Add explicit confirmation, model guidance, return refresh and manual recovery to the existing settings card.
- [x] Check denial, stale state, success, failures and model handoff with isolated fixtures and independent review. Keep the operator's external installation untouched.
- [x] Address review findings on observation retention, passive discovery, installer lifecycle and revocation. Recheck the corrected build before local activation.
