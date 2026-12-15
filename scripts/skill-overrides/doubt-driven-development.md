---
name: doubt-driven-development
description: Challenge a consequential, uncertain claim with counterexamples when a normal check leaves competing explanations.
---

# Challenge a claim

1. State the claim and its contract. Separate observations from assumptions.
2. Identify the smallest counterexample that would disprove it. Try a boundary,
   an interrupted operation, an unexpected actor or a different order of events.
3. Compare competing explanations. Choose an authorized local probe whose
   observable result distinguishes them. For example, if retry is claimed safe,
   consider a committed write followed by a lost acknowledgment. Check whether
   a repeat can produce a second effect.
4. Record the observation, impact and remaining uncertainty. Revise or narrow
   the claim if the evidence contradicts it. Stop when the decision is supported.

## Independent review

If a separate perspective could resolve a material uncertainty, report the
specific question. Only the Lead may schedule authorized review through Deck.
Give a reviewer the minimum permitted artifact and contract without suggesting
a verdict. Request a reproducible counterexample and its consequence. Verify
findings against evidence before acting. Do not launch external reviewers,
export project context or describe a local self-check as independent review.
