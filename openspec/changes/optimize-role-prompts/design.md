# Instruction placement and evaluation

## Shared discovery index

The user accepts roughly 1,000 to 2,000 tokens for discovery. Use full catalog names and existing descriptions for all roles. The initial 24 entries measured 874 reference tokens with one name and description per line. Keep one metadata source and measure the assembled prompt separately. Earlier role-specific mappings are superseded. Keep authority and verification requirements independent of the index. A search result describes available choices. A successful load confirms delivery only.

## What goes where

| Layer | Decision |
|---|---|
| Role | Keep purpose, non-negotiable scope, routing cues, authority, completion and evidence. Preserve Git discard protection even when tools are unavailable. |
| Assignment | Supply the goal, current constraints, relevant artifacts and limited skill hints for this task. |
| Skill | Load recurring domain procedures, examples and checklists where they change decisions. Keep trigger metadata short and specific. |
| Host | Preserve enforced tool scopes, permissions, task ownership, continuity and receipts. Never infer a grant from prompt text. |

## Baseline

At `e17edade`, the six UTF-8 role bodies sum to 75,249 bytes. Counting each nonblank line once removes 50,202 bytes from storage in theory. A model receives one selected role body plus shared text, runner additions, tools and task-specific content. Moving a paragraph to a common string that is still sent provides no input saving.

| Role | Body bytes | With shared skill guidance |
|---|---:|---:|
| Lead | 13,409 | 14,622 |
| Investigate | 11,518 | 12,731 |
| Architect | 11,835 | 13,048 |
| Apply Fast | 12,876 | 14,089 |
| Apply Deep | 12,898 | 14,111 |
| Quality | 12,713 | 13,926 |

The session catalog has 61 unique names and 344 text resources. The standalone archive contains 24 of those skill IDs. Catalog lookup uses literal terms. At baseline, `scalability` misses `scalable-system-architecture`. Registry discovery, native runner skills and Deck's packaged skill tools differ.

## Evaluation sequence

The [standalone audit](../../../docs/skill-audit/standalone.md) and [historical session audit](../../../docs/skill-audit/session.md) cover the original catalog. The user subsequently requested removal of all hidden design skills. Exclude them from further optimization. Use the standalone manifest as the membership boundary. Retain migration fingerprints separately from executable instructions.

1. Compare canonical bodies and assembled text against the baseline by role. Count the handoff and conditional overlays separately. Check the exact Git guard, role scope and existing project policies before and after edits.
2. Review all 61 skills against current sources. Require evidence tied to the skill goal, an actionable disposition and a testable case. Include examples where the skill should stay unloaded. Treat an unsupported deprecation claim as uncertain.
3. Address broken references and technology routing before relying on skill-only procedures. Preserve existing Code Economy delivery until evidence supports a change. Compare measured tool payloads including discovery and resource listings.
4. Evaluate fresh, resumed and reseeded assignments. Treat host fixtures as evidence of delivery only. Report model behavior, cost and latency as unknown unless evaluated on matched real runs.
5. Regenerate the affected Spanish audit pages from the final English candidate and compare originals. Keep user-managed files and session state intact.
