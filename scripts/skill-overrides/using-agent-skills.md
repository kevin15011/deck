---
name: using-agent-skills
description: Find a relevant available skill when its ID or scope is unclear.
---

# Choosing a skill

Start with the requested outcome and the active assignment. A routine factual answer
needs no lifecycle procedure. Respect explicit skill requests and role requirements.

1. Check the active catalog. In Deck, load a known ID with `deck_skill_load` or
   search by topic with `deck_skill_search`. In standalone use the runner's exposed skills.
2. Select the smallest set that changes a decision or check. Metadata describes
   candidates and grants no permissions. Verify the exact ID before loading it.
3. Open supporting resources only for the step that needs them. Use exact listed
   paths. Standalone scripts may be absent from session resources.
4. If a procedure is missing, use the assigned role's guidance. Report a required
   capability gap and continue independent work within scope.

## Examples

- For a consequential unresolved choice, consider `interview-me`. For comparing
  early directions, consider `idea-refine`. Skip both for a clear change.
- For backend contracts, look for `api-and-interface-design`. For ownership or
  backpressure, look for `scalable-system-architecture`. For query plans, look for
  `database-design-and-optimization`.
- For an unexplained failure, look for `debugging-and-error-recovery`. For a
  verification decision, look for `deck-verification`. Use `playwright-cli` only
  when the browser interaction matters and that CLI is available.
- For page quality, look for `web-quality-audit`. For release decisions, look for
  `shipping-and-launch`. Neither is a routine follow-up to implementation.
