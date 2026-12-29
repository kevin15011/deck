# Integrate Deck Forge

## Why

People want Deck to work on several tasks at once without mixing their changes, and to pick up labeled GitHub issues while they do something else. Deck Forge is an independent tool, written in Blood, that owns Git worktrees, the work queue, GitHub eligibility, publication and pull request tracking. Deck has to start it, authorize it and give it visible sessions to work in.

## What changes

- An experimental Deck Forge entry in settings. It is off after installation, and each project is enabled separately.
- Named assignment profiles that the host stores as immutable revisions, so work continues with the profile it started with while the browser is closed.
- A private channel to bounded `deck-forge rpc` child processes. Deck owns the timer. There is no daemon and no listening port.
- Visible Deck sessions bound to one Forge worktree, with the ordinary permission choices and durable admission.
- An ordinary visible coordinator session that uses project-scoped Forge
  tools to launch approved work and follow up on CI and review evidence.
- Issue creation from ordinary Deck sessions, with approval remaining a
  separate user action.

## What does not change

Ordinary sessions, project trust, permission consent, external path access and browser profiles keep their current behavior. If Forge is missing, broken or incompatible, only Forge is affected.

## Permanent limits

Forge and its sessions never merge or approve a pull request, enable auto-merge, dismiss a review or bypass a check. Deck never gives Forge an administrator credential. Deck never answers a permission prompt on the user's behalf for this work.

## Sources

The product decisions and wire contract live in the `kevin15011/deck-forge` repository: `openspec/changes/deck-forge-v0-1/` and `protocol-v1.md`. This change records only Deck's side. Source evidence was read at `e4fb93b2` (v2.6.0).
