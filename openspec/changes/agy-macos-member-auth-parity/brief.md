# Reuse the signed-in Antigravity account for macOS members

## Trusted-project experiment

The user authorized a separate opt-in experiment after the isolated-account investigation below. A macOS project marked trusted may explicitly select the signed-in Antigravity user context for its Antigravity members. The provider's native tools then have the effective permissions of that process, including possible access outside the project. Existing projects default to the isolated launcher. Project trust alone does not enable the experimental mode.

### Launch decision

Use Deck's trusted project identity and a Deck-controlled selection for that project. Evaluate both at member dispatch. Keep the member bridge, task ownership, role and attempt checks. A host-context member must not receive approvals based on the assumption that Deck's member Seatbelt profile surrounds its native tools. Use provider-managed sign-in in place. Installation and the user's running daemon are outside the trial.

### Experiment acceptance

- Demonstrate the isolated path for a default project and the absence of any host-context launch for an untrusted project or a stale assignment.
- Exercise the explicit mode in a disposable trusted project. A real Antigravity Architect must return the assigned unique acknowledgment through Deck.
- Verify that other providers, Linux and the separate Antigravity Lead launch keep their existing routing. Independently review the trust checks and approval behavior before proposing installation.
- Disable the selection for future launches to return the project to the default policy. Do not resume a native context across a change in authority without verifying its binding.

### Trial result

A disposable trusted project with explicit test-build selection delegated to the signed-in Antigravity 1.5.28 Architect. Deck recorded a completed final report matching the unique text challenge. The member bridge observed one inventory request, zero tool calls and zero permission requests. The trial processes exited. This demonstrated account reuse and the text round trip. Enforcement of permissions over native tool execution was outside this trial. Selection remains test-only.

### Local release

Expose the explicit selection in the authenticated project's settings for macOS. Explain the native provider tools' host-user access at the point of selection. New and existing projects begin in isolated mode. Bind the selection to the trusted project identity, clear it on trust revocation and test the restart behavior. Exercise the shipped selection path in a disposable project, review its authority checks independently, and verify the release executable before replacing the local launch path. The user will restart the running application manually.

## Earlier isolated-account investigation

An authorized Antigravity member and its child tools may use the same Antigravity account, matching the trust boundary of the Linux member's read-only account file. The user selected this scope for all member roles assigned to Antigravity. The Lead has a separate launch path that already opens an authenticated ACP session in the host user context.

## Requirements

- A fresh delegated member must be able to open a session with the existing user-selected account, including on a Mac where Antigravity stores the session in Keychain and the shared profile contains no OAuth file.
- Limit the authorization to the Antigravity account and the assigned member. Preserve file, execution, network, project and MCP authority for each role.
- Preserve the supported file-backed path and the Lead launch. Keep authentication material out of Deck's task database, diagnostics and logs.

## Design checkpoint

Identify and prove a supported item-specific authorization mechanism with a synthetic store before choosing a production design. Record which principal authorizes the operation, which account it can use, how unrelated items remain inaccessible, and how an attempt's access ends. The prior loopback permission fix addresses a separate stage of startup.

### macOS 26.2 fixture result

A disposable Keychain item accepted its authorized executable and denied a different executable. A later launch of the authorized executable retained that access. A second synthetic account that trusted the same executable was also accessible. Separately protected items remained inaccessible.

Deck can decide when to launch a member. The item ACL alone does not restrict that launch to the account selected for the assignment. The installed Antigravity CLI 1.5.28 help and public ACP interface exposed no selector for that item. This rules out relying on the executable ACL alone. The member authentication change remains unimplemented.

## Acceptance

1. Exercise positive and negative controls with disposable identities. An assigned member can use the permitted account; unrelated items and unauthorized attempts remain inaccessible.
2. Verify the existing file-backed case and the Lead path through their normal entry points.
3. Test the actual macOS member launch and record a unique final acknowledgment from the selected Antigravity member. A host-only sign-in status or session-open result covers only the host path.
