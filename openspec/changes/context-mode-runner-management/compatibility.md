# Context Mode in Deck

Use Settings → Agents & tools → Context Mode to inspect each runner. **Refresh** checks local state and can reconcile registrations Deck already manages. **Update** uses the installation channel and can download software. **Repair** can authorize a legacy registration migration or recover a pending local transaction. Only eligible actions appear.

### Codex reports an obsolete registration

If Deck recognizes an obsolete server and four obsolete hooks but cannot establish ownership, startup and Refresh leave both files intact. Review the Codex card and select **Repair** once to authorize this migration. Cancel to keep the current settings. Deck preserves tool approval and visibility settings, removes only matching obsolete handlers and leaves hook trust decisions to Codex.

After repair, Codex can supply the server through its plugin. If the tool policy requires a separate entry, Deck records its fingerprint and follows future bundle replacements automatically while the entry remains unchanged. Editing the entry invalidates that evidence. Repair grants no right to uninstall an external plugin.

## Runner responsibilities

| Runner | Installation, update and ownership | What Deck checks and supplies | What remains under native control |
| --- | --- | --- | --- |
| Codex | Official marketplace and native plugin commands. An unchanged Deck receipt is required for removal. | Match the direct declaration, plugin cache, manifest, enabled native inventory and four plugin hooks. Keep the legacy deferred-tool policy when it cannot be represented by the plugin alone. | Codex chooses the effective registration and owns hook trust. Review changed hooks in Codex. A tools list can omit the release number. |
| Claude Code | User-scope plugin commands and the native installation registry. An external installation has no Deck uninstall right. | Check the selected bundle, global and project declarations, and SDK server identity and tools. Check Deck coordination again on an isolated retry before input. Exclude the optional plugin for members. | Claude owns marketplace updates, project configuration and hook execution. A user-defined hook stays under native policy. |
| OpenCode | Respect external declarations. For a Deck installation, stage an npm package in a private store, seal it and select the local plugin. | Project and global configuration, merged declarations, package identity and connected tool inventory. Exclude collisions and restricted roles. Use Deck's existing qualified 1.19.1 connected route. | The native plugin provides its event handlers. A package probe cannot prove that OpenCode delivered a hook. Other CLI generations require separate protocol qualification. |
| Antigravity | Stage and verify a private standalone package. Preserve external MCP configurations and project data. | Supply a constrained server to eligible ACP Lead launches with existing alias, nonce and tool permission checks. Never mount it for members or sandboxed Leads. | External registrations and enablement remain native. Deck does not provide Context Mode hooks through ACP. |

The hybrid design avoids sharing mutable package directories across incompatible loaders. Codex and Claude retain their own version and trust models. OpenCode and Antigravity can use private local releases without an npm fetch during a turn. The common lifecycle stores the Deck preference and ownership evidence under `~/.local/share/deck2-context-mode-v1`. Private selection IDs are reserved before activation so a restart on either side of the pointer change can identify the owned package. Package verification is still required before removal.

## Reading the evidence

- An installed version describes the selected package. An active version requires a live, project-scoped runtime observation. A missing version, a non-release server string such as `dev`, or conflicting live versions leave it unknown. Available version depends on catalog evidence.
- A local probe checks initialization and the expected tools within a time, size and pagination bound. It runs in a temporary home with process-group cleanup. It cannot grant approval or prove the runner executed a hook.
- Refresh leaves custom configuration alone. Codex repair recognizes the old generated server and four exact obsolete groups only when removing them would preserve every other group's position. If deferred-tool policy requires the explicit server, Deck rebinds its script, fingerprints the declaration and checks precedence. Editing the declaration invalidates the fingerprint. A journal with exchanged files remains available for recovery. Unpublished candidates can be discarded and recomputed.
- A periodic check runs every 15 seconds, with additional wakeups from launch preparation and management operations. A new artifact identity invalidates old observations. The watcher can defer writes while work is active. A request that sees pending changes may need a later Refresh to see the final state. Installation and removal require settled work. Active attempts retain their identity, trust and permission checks. A pending or interrupted input is never retried by this mechanism.
- Version visibility is intentionally limited. Deck does not poll npm for the newest version at every launch. An externally updated native plugin can become available before a parked or active process adopts it.

## Related tools

Codebase Memory requires a running service plus index coverage for the selected project. RTK requires a binary and separate evidence of command rewriting for that runner. Playwright CLI requires a working browser in addition to the CLI. Existing tool-specific controls remain in place. This change does not migrate their stores or install their hooks.

## Upstream contracts

The [Context Mode Codex guide](https://github.com/mksglu/context-mode/blob/main/docs/install/codex.md) and [Codex hooks documentation](https://developers.openai.com/codex/hooks/) describe the plugin and approval boundaries. [Claude plugin management](https://code.claude.com/docs/en/plugins/install) covers scope and marketplace updates. [OpenCode plugin loading](https://opencode.ai/docs/plugins/) describes file and package sources. [Antigravity MCP](https://antigravity.google/docs/mcp/?tab=cli) describes user registrations and server disablement. Deck's effective launch restrictions above also depend on the selected runner protocol and project authority.
