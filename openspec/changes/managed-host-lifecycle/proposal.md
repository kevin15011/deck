# Managed host lifecycle for issue #55

## Why

The ordinary restart path replaces the current process with exec. Signed activation starts a candidate and the previous host exits. Tracking that host as the service manager's main PID risks losing the newly activated host. A second launch can also race with rollback.

## Scope

Establish a stable parent for login-managed hosts on macOS and Linux. Preserve standalone CLI behavior, update authorization, private readiness, rollback and session continuity. Cover registration, stop and recovery boundaries. This change defines the design before implementation. Browser restoration and any change to automatic activation policy remain separate work.

## Impact

The installer, CLI, host and updater will share a versioned lifecycle protocol and durable recovery rules. Existing manual installations must continue working without a user service manager. Follow the self-update-and-deck-cli and execution-continuity changes. The first managed update must target a compatible host.
