# Local build publisher trust

## Decision

Use a single reviewed source pin as a last resort for standalone CLI hosts. An install-time variable alone would have to be set repeatedly by developers. Fetching a verification key from the release endpoint at runtime would allow that same endpoint to redefine the publisher.

The official repository public variable was independently checked against the detached Ed25519 signatures on both stable v2.4.0 manifests from commit 71add00f. Only this public material belongs in the tree.

## Configuration and boundaries

- Evaluate the process opt-out before constructing the network client. Disable all updater network activity for opted-out hosts. Isolate automated host launches, allowing signed loopback fixtures to opt back in deliberately.
- Resolve explicit URL and public key independently, with runtime settings preceding build settings. Preserve explicit key-only use with the official endpoint. An explicit URL without an explicit key stays unconfigured. Invalid explicit settings must never fall back to the pin.
- Select the official URL and pin together only for an unconfigured standalone host. Keep the library entry point opt-in. Reuse the existing polling loop, API, UI, signed metadata checks and supervisor. No decision depends on an executable path, caller identity heuristic or UI visit.
- Keep the private key in the existing signing environment. For rotation, coordinate the source pin, release public variable and signer. Provision the replacement through a trusted distribution or administrator override before relying on the replacement signer. An old install that cannot verify the new signature needs a trusted manual upgrade. Do not accept keys supplied by update metadata.

## Rollout and rollback

Enable after hermetic configuration and daemon tests and independent review. Operators may disable discovery without changing state. Reverting the fallback restores explicit-only local configuration. No installation or restart of an operator's running Deck is part of this change.
