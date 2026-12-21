# Deck changelog

## [2.5.0](https://github.com/kevin15011/deck/compare/v2.4.0...v2.5.0)

### Sessions and agents

- Follow-ups to the same task can resume a compatible runner session. New tasks and independent reviews start fresh.
- A busy Codex Lead can receive a reminder when messages or team results are waiting. The reminder leaves the queue in order.
- In trusted projects, Antigravity follows your session's shell approval settings. Approvals for commands that request daemon mode or a sandbox bypass apply to one invocation only.
- Deck recovers more reliably when restarting on macOS and can start work while optional MCP tools are still loading.

### Working in Deck

- Dock the terminal on either side of the chat or below it. Your browser remembers panel sizes, visibility and chat preferences for each session.
- Open a notification to reveal its chat. On mobile, the keyboard closes once Deck accepts your message.
- Choose which runner quotas appear and refresh usage in Settings. Runner and tool maintenance actions are available again.
- Create shortcuts for Firefox and Zen. Standalone source builds can now check for signed updates.

## [2.4.0](https://github.com/kevin15011/deck/compare/v2.3.0...v2.4.0)

### Before you upgrade

- **Web terminals are on by default** if you have no saved preference. This lets you open shells from the host and paired Tailscale Serve devices. Deck respects a saved Off setting. To change access, open Settings on the host. Turning terminals off closes active shells.
- **External files in trusted projects.** For supported file operations, Deck no longer asks for approval solely because a file is outside the project. Role permissions, protected paths and runner restrictions still apply.
- **Dictation now uses Handy** and starts disabled. Install Handy on the host, download and select a model in Handy, then enable it in **Settings → Agents & tools → Handy**. Previous model choices do not carry over. Review **Legacy dictation files** to reclaim space. Linux and WSL require a graphical session.
- **Live preview** defaults to on in each browser. Turn it off to keep audio in the browser until you stop recording. Deck transcribes the full recording on the host and adds the result to your draft.

### Working in Deck

- Edit project text files in **Review → All**. If a file changes on disk, Deck warns you so you can copy your edits before reloading.
- Send messages up to 256 KiB.
- Manage supported runner updates in Settings. Deck holds queued work during maintenance and checks runner readiness before resuming.
- On macOS, Antigravity members use your signed-in account. They cannot receive live steering.
- On macOS, Deck restores lost Tailscale Serve listeners after restarts. If you use another port, Deck offers to switch back to 443 when available.
- Leads and members can search a shared skill catalog. The [Spanish reference](docs/prompts-es/README.md) explains agent roles, prompts, skills and tools.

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
