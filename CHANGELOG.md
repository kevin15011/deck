# Deck changelog

## [2.3.0](https://github.com/kevin15011/deck/compare/v2.2.2...v2.3.0)

### Upgrading Context Mode

If Codex shows **Registration needs repair**, choose **Repair** once to let Deck replace the obsolete server entry and remove matching obsolete hooks. **Refresh** leaves unclaimed entries untouched. Deck can follow later plugin updates while the repaired entry retains its original fingerprint. Codex still controls hook approvals.

Settings now reports installation, active version and verification separately for Codex, Claude Code, OpenCode and Antigravity. An installed plugin can still need attention if the server cannot start or hooks await approval.

### Session recovery

- A lost Lead connection no longer automatically cancels delegated work. Members with valid authority can finish and report results.
- Deck keeps partial replies and resumes the queue after confirming that the interrupted process has stopped. It does not replay the interrupted turn.
- Codex sessions tolerate changes to interface preferences and ignore late events from known completed turns. Changes to project trust still require revalidation.

### Navigation and notifications

- Drafts survive session switches and window resizes. Replies in hidden conversations stay unread until you open them.
- Browser notifications show the session name and a short reply preview. You can send a test notification to the current browser.

### Maintenance

The host now separates session tool permissions, delegated task processing and remote access checks. The frontend shares navigation logic across chat, mobile views and project terminals.

See [#22](https://github.com/kevin15011/deck/pull/22), [#23](https://github.com/kevin15011/deck/pull/23), [#24](https://github.com/kevin15011/deck/pull/24) and [#25](https://github.com/kevin15011/deck/pull/25) for the changes and verification details.
