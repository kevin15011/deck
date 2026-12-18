# Which instructions earn a permanent place in Deck?

Research notes · 2026-12-15 · Source snapshot `e17edade`

## First hypothesis

Keep the role's job, unique decisions, safety and authority boundaries, and expected evidence visible. Test whether the executor can discover the right skill from its assignment and tools without repeated explanations about context ownership. Leave the live prompts unchanged until the comparison is ready.

## What the evidence supports

| Evidence | Implication for Deck | Limit |
|---|---|---|
| Anthropic's [prompting guide](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices) describes a short role statement as a way to steer behavior and tone. | Write an operational role statement and test whether extra persona details change task outcomes. | This guidance does not establish a universal prompt length. |
| [Harness design for long-running apps](https://www.anthropic.com/research/harness-design-long-running-apps) reports testing individual removals after a larger simplification regressed. With Opus 4.6 the team dropped sprints and moved evaluation to the end. Evaluation still helped at the model's capability boundary. | Change one factor per trial. Recheck assumptions after model upgrades. Preserve independent review where risk requires it. | The experiments involved app building with Claude. Other runners and tasks require their own checks. |
| [Effective context engineering](https://www.anthropic.com/research/effective-context-engineering-for-ai-agents) recommends starting with essential information and adding guidance for observed failures. [Anthropic's multi-agent research system](https://www.anthropic.com/engineering/multi-agent-research-system) discusses precise assignments. | Keep the stable role small. Put the specific goal, scope, evidence, available tools and expected result in the handoff. | A vague handoff can cause omissions or duplicated work, even with a capable model. |
| [Equipping agents with Agent Skills](https://www.anthropic.com/research/equipping-agents-for-the-real-world-with-agent-skills) separates discovery metadata, task-specific instructions and supporting resources. | Test short discovery cues for frontend, backend, data and scaling work. Load only relevant procedures and examples. | Deck has explicit search and load calls. Native Claude skill discovery cannot be assumed for other runners. |

## First comparison at `e17edade`

The [six packaged roles](../../../crates/host/assets/session-roles.json) each contained the same 233-byte UTF-8 bullet beginning with `Skill content belongs`, excluding its newline. [Role assembly](../../../crates/host/src/session_roles.rs#L193) selects one role and appends shared guidance. The six stored copies do not all enter one prompt. Byte counts do not predict billable tokens.

1. Compare the current role with a copy that removes only the explanatory bullet. Keep the skill tools, safety and permission rules, assignment and environment identical. If discovery regresses, test a short instruction at the point of use.
2. Include direct work, a fresh specialist, a resumed specialist, two roles needing the same skill, an unavailable skill and a task that requires no skill. Check whether the right executor obtains the required material and whether unnecessary loads disappear. [Delivery logs](../../../crates/host/src/session_skills.rs#L107) show retrieval. Evaluate the actual output separately.
3. Compare task completion, test evidence, permission violations, duplicate tool calls, total input and output tokens including skill responses, cached usage where available, and latency. Repeat matched cases per runner and model. Report the distribution and failures, including missing usage data. Reject a change that loses a required control.
4. Test OpenSpec routing separately. Include a localized edit, a matching active change, an explicit user directive and a protected cross-component change. Preserve the correct escalation and ownership decisions before moving procedure details into a skill.

## Cross-runner evidence

[OpenAI's skill guide](https://learn.chatgpt.com/docs/build-skills) describes how the Codex CLI default inventory switched from including descriptions to names and paths in 0.176.0. [OpenCode](https://opencode.ai/docs/skills/) uses the description for native discovery. [Gemini's prompting guide](https://ai.google.dev/gemini-api/docs/prompting-strategies) recommends specific instructions and iteration on the intended task. Test triggers through Deck's own catalog and through each relevant native path. The [Agent Skills specification](https://agentskills.io/specification) separates main instructions from optional focused resources.

[OpenSpec's workflow](https://github.com/Fission-AI/OpenSpec) describes proposals, requirements, design, tasks and archival. Deck's rules for when to plan and who writes shared records are local decisions. Avoid presenting a particular optional file layout as a universal OpenSpec requirement.

## Why measure each skill

[SkillsBench](https://arxiv.org/abs/2602.12670) reports a 16.6 percentage point average gain across curated tasks. [SWE-Skills-Bench](https://arxiv.org/abs/2603.15401) found no statistically significant effect for 92 out of 98 skills in its software engineering setting. [Evaluating AGENTS.md](https://arxiv.org/abs/2602.11988) found higher inference costs when adding repository context in its study. These studies compare different inputs, tasks and systems. They do not predict the marginal value of a specific Deck skill.

These are proposed experiments. No model comparison or token savings have been measured yet.
