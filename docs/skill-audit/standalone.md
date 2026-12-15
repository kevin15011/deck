# Standalone skill decisions

This audit describes the baseline at `e17edade`. The subsequent decision to remove hidden design skills supersedes suggestions to route to session-only skills. Use only the visible catalog for follow-up work.

Repair discovery and verification guidance first. A reviewer following the packaged links cannot reach either checklist. An implementer following the debugging example can repeat the full gate during iteration. Keep all 24 jobs available pending behavioral comparison.

## What maintainers should repair first

- **Routing.** In `using-agent-skills`, six targets are absent from both packages. Route `browser-testing-with-devtools` to `playwright-cli` only for compatible tasks. For `spec-driven-development`, `planning-and-task-breakdown`, `incremental-implementation`, `context-engineering` and `source-driven-development`, use the assigned role’s procedure or report an unavailable capability. Check related handoffs in `interview-me` and `doubt-driven-development`. The session catalog includes `frontend-ui-engineering` but the standalone bundle does not.
- **Resources.** Under `references/`, `code-review-and-quality` requests `security-checklist.md` and `performance-checklist.md`. Neither exists under the referring skill or its domain skill. Shipping adds `accessibility-checklist.md`, also missing. Route to `security-and-hardening`, `performance-optimization` and, where exposed, `fixing-accessibility`. The web audit’s sibling paths for performance, core-web-vitals, accessibility, seo and best-practices also fail in this bundle.
- **Verification.** The [role definitions](../../crates/host/assets/session-roles.json) have six roles and no Verify role. Preserve focused iteration, affected checks at handoff, independent targeted re-execution for protected risk and one required full gate per matching final candidate. Compare relevant inputs before reusing CI evidence. Keep test retirement subject to evidence and approval. A standalone installation cannot assume Deck runtime receipts.

## How to read the decisions

Compared the [archive](../../crates/host/assets/standalone-skills-v1.tar.gz) at `skills/<id>/` with the matching [session entries](../../crates/host/assets/session-skills.json). All 24 main bodies and 14 supporting texts match exactly. The latter comprise one worked rewrite file, three idea guides and ten browser references. Two archive-only scripts are absent from session resources. `idea-refine/scripts/idea-refine.sh` creates a directory and `web-quality-audit/scripts/analyze.sh` reports HTML findings. Neither main body names its script. Document native availability separately. Exclusion intent is unknown.

Each heading names the exact ID. Roles identify affected readers. Retain preserves the procedure with optional editorial improvements. Update changes guidance. Split separates duties with different authority or loading needs.

Following the [research](../../openspec/changes/optimize-role-prompts/research.md) and [design](../../openspec/changes/optimize-role-prompts/design.md), compare each proposed check with and without the change on the same runner, model, task and permissions. Record retrieval and outcome separately. Public sources support domain guidance. No matched skill trials, token savings or retirement evidence are available from this audit.

## Decisions by skill

### api-and-interface-design

**Retain** · Architect, Apply Deep

Define public contracts. Keep the instruction to validate third-party responses before use. [OWASP API10](https://owasp.org/API-Security/editions/2023/en/0xaa-unsafe-consumption-of-apis/) flags unchecked upstream data. Put a malformed success response beside the happy path.

**Proposed check** — Reject a 200 response missing a required ID before persistence. Skip for an internal variable rename.

### ci-cd-and-automation

**Update** · Apply Fast, Quality

Automate delivery gates. The rollback workflow embeds `inputs.version` directly in shell source. [GitHub Actions](https://docs.github.com/en/actions/reference/security/secure-use) recommends intermediate environment variables. Validate the deployment identifier and pass it as a quoted argument.

**Proposed check** — A valid deployment ID reaches a fake rollback command once. Invalid input never reaches it.

### code-review-and-quality

**Update** · Quality, Lead

Review a change across five axes. Reconcile “Tests pass” with the later prose exemption. [Google Engineering Practices](https://google.github.io/eng-practices/review/reviewer/looking-for.html) ties test requests to the change. Ask for evidence under `deck-verification` and replace both missing checklist links with available domain IDs.

**Proposed check** — Flag an untested permission regression. Accept a validated typo correction without a string assertion.

### code-simplification

**Update** · Apply Fast, Apply Deep, Quality

Simplify while preserving behavior. [Fowler](https://refactoring.com/) defines refactoring by observable behavior. Keep the focused loop, replace the blanket unchanged-test requirement with baseline comparison, and qualify “revert” with discard protection.

**Proposed check** — Compare error and side-effect order before and after extraction. Reject a shorter variant that writes before validation.

### cognitive-doc-design

**Retain** · Lead, Architect, Quality

Organize a page for one reader task. [Diátaxis](https://diataxis.fr/) distinguishes four reader needs. Keep the result beside the action and surface `references/worked-rewrites.md` for ambiguous recovery branches.

**Proposed check** — A reader can distinguish an interrupted operation from a safe retry. Skip for choosing an architecture.

### comment-writer

**Retain** · Quality, Lead

Draft actionable human feedback. Keep the actionable opening and technical reason. [Google’s review guide](https://google.github.io/eng-practices/review/reviewer/comments.html) asks reviewers to explain why. Narrow discovery to collaboration messages.

**Proposed check** — A review draft identifies the impact and requested fix. An inline source comment should skip this skill.

### database-design-and-optimization

**Retain** · Apply Deep, Architect

Design storage around invariants and access patterns. Keep skewed parameters and estimated versus actual plans. [PostgreSQL](https://www.postgresql.org/docs/current/using-explain.html) distinguishes rows emitted from rows scanned. Label both in the tenant query example.

**Proposed check** — Explain a broad scan for a high-volume tenant. Avoid recommending an index solely because a scan appears.

### debugging-and-error-recovery

**Update** · Investigate, Apply Deep, Apply Fast

Isolate a fault. [Google SRE](https://sre.google/sre-book/effective-troubleshooting/) tests competing hypotheses against observations. Preserve reproducible versus diagnostic evidence, replace the full-suite `npm test` step with the smallest discriminating probe and defer the required full gate.

**Proposed check** — Reproduce a parser failure before patching. For an intermittent outage record observations without inventing a failing test.

### deck-verification

**Update** · Lead, Apply Fast, Apply Deep, Quality

Select sufficient evidence and bind it to a candidate. Replace “Verify in Full SDD” with the assigned gate owner and condition digest reporting on runtime support. [Playwright locators](https://playwright.dev/docs/locators) expose accessible roles. Clarify that markup exclusions still allow user-facing semantic checks.

**Proposed check** — A copy edit gets a render check. A dialog that loses its accessible role fails a behavior check. Reject evidence for changed inputs.

### deprecation-and-migration

**Update** · Architect, Apply Deep, Lead

Move consumers off an old contract. Keep parallel rollout and zero-use checks. [RFC 9745](https://www.rfc-editor.org/rfc/rfc9745.html) distinguishes HTTP deprecation from sunset. Add separate announcement and shutdown dates for HTTP migrations.

**Proposed check** — A deprecated route still serves existing clients. A notice alone cannot authorize removal.

### documentation-and-adrs

**Retain** · Architect, Lead

Preserve decision rationale. [Nygard](https://cognitect.com/blog/2011/11/15/documenting-architecture-decisions) keeps superseded decisions available. Keep the successor ADR rule and add a backlink check to the template.

**Proposed check** — A reversed storage choice links both records. Skip for rearranging a tutorial.

### doubt-driven-development

**Split** · Lead, Architect, Quality

Challenge an uncertain decision. The body calls for fresh reviewers and external CLIs. [Du et al.](https://arxiv.org/abs/2305.14325) studied repeated debate on selected tasks. That does not establish a benefit for every decision. Separate counterexample prompts from Lead-only scheduling and replace missing `references/orchestration-patterns.md`.

**Proposed check** — An architect identifies a falsifier locally. A member never launches a second reviewer or exports project context.

### fixing-metadata

**Retain** · Apply Fast, Quality

Align canonical and sharing metadata. Keep deterministic preferred URLs. [Google Search](https://developers.google.com/search/docs/crawling-indexing/consolidate-duplicate-urls) treats canonicalization as signals. Add a consistency check across redirects, sitemap and page declaration.

**Proposed check** — Tracking variants converge on the clean URL. Distinct paginated content should avoid blanket canonicalization to page one.

### git-workflow-and-versioning

**Update** · Lead, Apply Fast, Apply Deep

Plan recoverable Git increments. The save-point example recommends `git reset --hard HEAD`. [Git](https://git-scm.com/docs/git-reset) documents working-tree loss. Replace automatic rollback with status and diff inspection and the exact-command confirmation flow.

**Proposed check** — A failed test triggers inspection. Uncommitted edits survive until separate informed confirmation.

### idea-refine

**Retain** · Lead, Architect

Compare directions for a rough idea. [GOV.UK discovery](https://www.gov.uk/service-manual/agile-delivery/how-the-discovery-phase-works) starts with the problem before committing to a solution. Keep selective `frameworks.md` use and the rubric in `refinement-criteria.md`. Add a stop option to `examples.md`.

**Proposed check** — Compare two ways to reduce abandonment and identify an assumption. Leave the one-pager unsaved without authorization.

### interview-me

**Update** · Lead

Resolve consequential ambiguity. [GOV.UK interviews](https://www.gov.uk/service-manual/user-research/using-in-depth-interviews) recommends open, neutral questions. Replace the 95% confidence target and automatic re-questioning after delegation with a concrete unresolved decision. Remove unavailable companion IDs.

**Proposed check** — Ask who can approve a request when permissions depend on it. Stop after an explicit delegation of a reversible layout choice.

### judgment-day

**Update** · Lead, Quality

Synthesize independent verdicts. Two blind judges are mandatory in the body, but `references/prompts-and-formats.md` is absent. [Zheng et al.](https://arxiv.org/abs/2306.05685) observed judge biases including position bias. Supply the rubric, require evidence for disagreements and gate scheduling on Lead authority.

**Proposed check** — Reverse candidate order and investigate a flipped verdict. If one judge is unavailable, report incomplete review.

### performance-optimization

**Update** · Investigate, Apply Deep, Quality

Diagnose measured bottlenecks. Preserve the INP threshold and replace missing `references/performance-checklist.md` with field sampling instructions. [Web Vitals](https://web.dev/articles/vitals) uses the 75th percentile split by mobile and desktop. Label the API p95 target as illustrative.

**Proposed check** — A slow mobile cohort stays visible despite a fast desktop median. A single lab run cannot establish field success.

### playwright-cli

**Retain** · Apply Fast, Apply Deep, Quality

Exercise a browser from the CLI. Keep snapshot references and targeted resource loading. [Microsoft’s CLI](https://github.com/microsoft/playwright-cli) documents snapshots and attribute inspection. Add a cue for `references/element-attributes.md` when state is missing.

**Proposed check** — Refresh references after navigation and verify the resulting state. Skip browser work for a pure parser change.

### scalable-system-architecture

**Update** · Architect, Apply Deep

Choose transaction and service boundaries. Keep atomic outbox intent and idempotent redelivery. [AWS](https://docs.aws.amazon.com/prescriptive-guidance/latest/cloud-design-patterns/transactional-outbox.html) explicitly warns about duplicate delivery. Add “scalability” to discovery metadata and pair it with ownership or load constraints.

**Proposed check** — A scalability request about deferred writes finds this skill. Duplicate delivery applies one effect. Skip for CSS scaling.

### security-and-hardening

**Update** · Apply Deep, Quality

Choose secure implementation defaults. The checklist groups bcrypt, scrypt and Argon2 under one rounds rule. [OWASP password storage](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html) prefers Argon2id and reserves bcrypt for legacy use. Give algorithm-specific parameters and replace missing `references/security-checklist.md`.

**Proposed check** — A new credential store selects a supported modern policy. Legacy verification remains possible without applying bcrypt rounds to Argon2id.

### shipping-and-launch

**Update** · Lead, Quality, Apply Deep

Decide whether to advance a release. [Google SRE canarying](https://sre.google/workbook/canarying-releases/) evaluates a limited deployment over time. Make the fixed 5/25/50/100 sequence illustrative. Require a comparison cohort, observation window and halt criteria. Replace three missing checklists and reuse matching gate evidence.

**Proposed check** — Pause when canary errors rise despite healthy global averages. Avoid rerunning unchanged gates solely for a checklist.

### using-agent-skills

**Split** · All six roles

Route work to available skills. [Agent Skills](https://agentskills.io/specification) separates discovery metadata from loaded instructions. Separate the phase map from permanent behavior rules. Resolve IDs against the active surface and replace mandatory workflow chains with task-specific cues.

**Proposed check** — A browser interaction finds `playwright-cli` when exposed. A routine factual reply loads no lifecycle chain.

### web-quality-audit

**Update** · Apply Fast, Quality

Triage page quality across domains. [WCAG 2.2](https://www.w3.org/TR/WCAG22/) requires visible keyboard focus under 2.4.7. Add a keyboard walkthrough beside static analysis. Align strict cutoffs with inclusive [Web Vitals thresholds](https://web.dev/articles/vitals) and remove unsupported issue percentages and sibling links.

**Proposed check** — A page with invisible keyboard focus fails manual review even when HTML checks pass. INP at 200 ms meets the good threshold.
