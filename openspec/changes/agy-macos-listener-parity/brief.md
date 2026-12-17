# Antigravity member listener parity on macOS

## Decision and scope

Deck's Linux member launcher inherits the host network namespace. Antigravity 1.5.28 opens an ephemeral IPv4 loopback listener when it handles ACP session creation. The macOS member launcher currently denies that operation. Allow IPv4 TCP listeners in the macOS Antigravity member profile so the same runner can start on either platform.

The approved permission includes binding to all IPv4 interfaces. Antigravity normally requests loopback. Its choice of address is application behavior, and the sandbox grants the capability to the member process tree. Apply this change to the Antigravity member profile with its existing filesystem, execution, outbound network and bridge policies.

## Design

Use the existing Seatbelt listener rule if its effective behavior satisfies the boundary checks. Preserve ACP over stdio. A socket transport setting for the internal server did not surface in the installed CLI or public configuration. Reassigning Architect to a different provider would change the user's selected runner.

## Acceptance and verification

- Run a member-profile probe on macOS. An ephemeral IPv4 loopback listener must accept a local connection. A wildcard bind is permitted under the selected Linux-compatible policy.
- Exercise an existing restriction in the same profile and review the profile delta for unrelated grants.
- Launch an isolated Deck instance using the candidate and delegate a unique acknowledgment to an Antigravity Architect. Verify the exact final task report and distinguish provider failures from sandbox startup failures.
- Independently re-execute the focused sandbox check and review the candidate before handoff. Keep the user's active session running during verification.

## Rollback

Removing the Antigravity member listener grant restores the earlier sandbox policy and its known session creation failure on macOS.
