# Remove project location as a separate runner authorization requirement

The user superseded the once-per-target prompt. For a trusted project, an agent that may perform a native file operation in the project should be able to perform that same operation on an external target without a Deck location prompt. Keep ordinary role, mode, identity and protected-resource checks. This applies to worktrees and unrelated folders, without registration. See the updated requirements and design. Earlier consent records must remain readable.

## Historical proposal, superseded

An agent may need a worktree or a project that was created elsewhere after the conversation started. Today an otherwise valid native member file request can fail the project boundary check without reaching the user. The observed Antigravity incident involved denied permissions and empty reports. The failed paths were unavailable, so that incident alone does not establish an external path.

Use Deck's existing permission surface to ask when a supported operation first needs an external target. Remember an explicit grant for the originating session across restarts. Share the target with eligible agents without changing their individual capabilities. No workspace setup, global switch, automatic worktree trust or project relocation is required.

This change concerns explicit file and directory operations mediated by Deck. It does not grant shell rights, rewrite provider sandboxes, relax native process restrictions, change the Review editor's save boundary or automatically repeat failed work.
