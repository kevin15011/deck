# Resolve the default during host configuration load

Use the missing preference branch in `Manager::load`. Distinguish an absent file in a usable host directory from a missing directory, a dangling link or an error reading existing state. Keep the initial manager and error fallback disabled.

Use the existing local configuration API and atomic save path. The client reads the effective value. Leave device binding, origin validation, WebSocket reauthorization, terminal creation and the busy-work guard intact.

A host operator can turn terminals off locally. Rolling back restores the old default for unset hosts and preserves explicit choices. No data migration is needed.
