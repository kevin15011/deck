# Removing hidden design skills

**Current behavior.** The [shared index follow-up](#shared-index-follow-up) replaces the per-role routing lists. The earlier measurements below document the comparison builds.

The 37 IDs present only in the original session catalog matched the standalone manifest's retired design keys exactly. Settings exposed the other 24. Generate the session catalog from the visible archive entries. Keep historical fingerprints so Deck can recognize earlier installations. Leave user files alone.

## Measurements

Baseline `e17edade`. Role asset SHA-256 `45452f40737919714cf46cc569765b55d1f3f805f53c367aae0f030ea04cc39a`. Count each decoded agentBody, two newlines and the Rust GUIDANCE string with tiktoken 0.12.0, o200k_base, encode_ordinary. Runner additions, tool schemas, user messages, role handoffs and conditional loads are excluded. These figures cannot predict live token usage or quality.

| Role | Baseline tokens | Candidate tokens | Reduction |
|---|---:|---:|---:|
| Lead | 2,865 | 2,185 | 23.7% |
| Investigate | 2,463 | 1,929 | 21.7% |
| Architect | 2,534 | 2,000 | 21.1% |
| Apply Fast | 2,721 | 2,034 | 25.2% |
| Apply Deep | 2,708 | 2,016 | 25.6% |
| Quality | 2,677 | 2,013 | 24.8% |

## What a load adds

For the same candidate, the Code Economy handoff block and heading add 363 tokens in isolation to Architect, Apply Fast, Apply Deep and Quality, including native resume. This block is unchanged. The fixed role savings per invocation range from 534 to 692 reference tokens. Do not add those savings together for a single role.

The following estimates use the same tokenizer on the compact UTF-8 JSON text of each main file response. Reconstruct the fields from [the load handler](../../../crates/host/src/session_skills.rs), with sorted keys and resource names, the content byte count, digest and delivery notice. They exclude discovery calls, tool framing, other resources and provider caching.

| On-demand load | Reference tokens |
|---|---:|
| scalable-system-architecture | 1,206 |
| database-design-and-optimization | 1,352 |
| web-quality-audit | 1,997 |
| using-agent-skills | 2,247 |
| deck-verification | 2,303 |
| api-and-interface-design | 2,624 |

For example, Apply Fast saves 687 fixed tokens. One extra API manual on a task that previously needed none would increase the comparison by 1,937 tokens before call overhead. If both candidates load that same manual, the fixed savings remain. Use actual retrieval counts for matched model trials before making a cost claim.

## Verification

Session asset SHA-256 `57d89abcb488349c94fb0254e1a2838d45fae705be8921ea78d8b1fd23c9bb93`. The JSON went from 3,325,141 to 327,064 bytes. Its contents are available on demand. The file size is unrelated to the initial context budget.

The new test first exposed `animation-vocabulary` in the original catalog. The manifest supplies the independent membership oracle. The checks fail on a retired search hit or direct load, a missing visible skill, a changed shared digest or a lost historical delivery. A separate MCP call exercises a retired resource path. Verified all 821 migration fingerprints, 38 shared texts and both protected role sections against their sources. The original external Deck 1 checkout was unavailable for end-to-end regeneration.

Focused rerun per AGENTS.md and the host test modules, 14 passed and one native diagnostic ignored in 1.38 seconds wall time.

```sh
python3 scripts/package-session-skills.py --check
source scripts/env.sh
cargo test --locked -p deck2 --lib -- session_skills:: session_roles:: session_catalog_matches_visible_skills_and_excludes_retired_ids same_content_resource_deliveries_survive_reopen_with_legacy_ledger packaged_skill_projection_keeps_receipts_and_retries_distinct
cargo test --locked -p deck2 --lib -- code_economy_targets_member_handoffs_and_lifecycle_quality bounded_handoff_preserves_claims_and_partial_predecessor qualified_continuity_uses_native_resume_and_only_confirmed_absence_reseeds
```

The second command passed three existing handoff and continuity fixtures in 3.54 seconds of test time. They check role-specific delivery on fresh and resumed assignments, preserved predecessor evidence and reseeding only after confirmed absence. The native runner is simulated. The fixtures cannot establish live model compliance.

## Retained skills after the audit

The next candidate preserves the role measurements above. It revises 23 of the 24 skills and one supporting example. The session package is 288,895 bytes. The four complete replacements and contextual edits live in [skill overrides](../../../scripts/skill-overrides). Apply them after computing legacy identities. Rebuild the visible bundle before regenerating the session catalog.

| Load | Original at e17edade | After optimization |
|---|---:|---:|
| using-agent-skills | 2,282 | 482 |
| scalable-system-architecture | 1,206 | 1,196 |
| web-quality-audit | 1,997 | 1,963 |
| deck-verification | 2,303 | 2,273 |
| api-and-interface-design | 2,624 | 2,626 |
| database-design-and-optimization | 1,352 | 1,394 |

The API and data guides grew slightly. Judge these loads on whether they improve the decision. Never sum all the rows as the savings for one request.

The session SHA-256 is `bbce7c72c6a464a6bb3d32da141adc0fddd99cc5834e7e44cb4d0f2f8e46ff53`. The archive SHA-256 is `3d202338e77a0dfd2e41212ed00ba9c9c639367d12d8307b8fe9e6d0ace9f12c`. Reapplying package_guidance to the original archive contents and manifest reproduced the compressed bytes. All 42 members preserved modes, both standalone scripts and the license retained their original bytes, and the 821 migration fingerprints matched.

The discovery test originally failed on `scalability`. It checks the first result for twelve English and Spanish queries against the intended engineering domain. Exact ID ranking also faces a deliberate competing match. The legacy uninstall fixture now uses an unchanged multi-file example to distinguish original ownership from edited installations. The focused rerun passed 13 tests in 7.22 seconds.

```sh
python3 scripts/package-session-skills.py --check
cargo test --locked -p deck2 --lib -- session_skills:: standalone_skills:: same_content_resource_deliveries_survive_reopen_with_legacy_ledger packaged_skill_projection_keeps_receipts_and_retries_distinct
```

## Review of the retained catalog

Quality inspected the six roles, the skill sources, generator code and host delivery paths. Its static review found no blocking issue. The review runner lacked shell access. Lead verified the archive and focused host tests separately. The additional `cargo test --locked -p deck2 --lib -- migration::tests::` run passed 28 cases in 2.97 seconds. A preview requiring a live Deck 1 installation was ignored.

Two advisory items directly affect discovery across runners. The original four Spanish keywords worked while other common engineering terms and punctuated queries such as `API?` missed. The idea refinement skill also assumed Claude's specific tools. Check both issues after the targeted follow-up. No live provider, user installation or deployed daemon was part of this review.

## Final candidate after review

The role asset is unchanged. The session catalog is now 288,948 bytes, SHA-256 `fc4197cfc71177a0256714c227dbc1677fc1c4b868c85433184f8d932832ece5`. The matching standalone archive is `52a7b0699308ec1a0bd647467532e4d49940ef8ae4c5af6583ad888900487daa`. This revision supersedes the intermediate measurements for two skills.

| Main file response | Original reference tokens | Final reference tokens |
|---|---:|---:|
| idea-refine | 2,125 | 2,102 |
| scalable-system-architecture | 1,206 | 1,197 |
| using-agent-skills | 2,282 | 482 |
| interview-me | 3,547 | 326 |
| doubt-driven-development | 3,890 | 374 |
| judgment-day | 801 | 411 |

The first two entries changed after review. Idea refinement now uses the available question, search and file-reading capabilities. Architecture metadata covers frontend, backend and overload. No design profiles returned. The other four entries show the complete replacements.

The pre-fix search missed `API?` and matched the word fragment `scalabil`. The revised checks cover exact ID priority, whole terms, punctuation, Spanish topic aliases and disambiguation of data security. The role validator now exercises Lead's routing section and every verification section. The packaging scripts use explicit UTF-8 and reject unknown replacement names.

The Lead reproduced all 42 archive members and the complete compressed bytes from the Git baseline and checked the session generator under an ASCII locale with Python UTF-8 mode disabled. All 821 legacy fingerprints and 38 shared text bodies matched their respective sources. The [Spanish index](../../../docs/prompts-es/README.md) covers 121 pages including the revised role and skill translations. Original bodies were compared verbatim. Linguistic review was targeted. Cost, retrieval behavior and task success on live models require separate matched trials.

## Final host gate

The command from AGENTS.md and the macOS CI workflow, `cargo test --locked -p deck2`, exited successfully in 229 seconds including compilation. The runner reported 996 passed and 13 ignored across 17 suites. The run used the shared checkout, including pre-existing terminal work, with the project toolchain, a short macOS temporary directory, four test threads and the system sh shell. No live deployment occurred.

The scoped digest before and after verification was `bfe6ec1f9585053cf1b5ad5122d6175ccfc17a6d6858ae4e179a6e45e9b45e55`. Hash the concatenation of each sorted relative UTF-8 path, a NUL byte and the binary SHA-256 of its contents with SHA-256. Include the three catalog assets, session_mcp.rs, session_mcp/tests.rs, session_roles.rs, session_skills.rs, standalone_skills/tests.rs, both skill generators and the five files under scripts/skill-overrides. This identifies the 15 implementation files separately from documentation and unrelated local changes.

## Shared index follow-up

Each of the six roles now receives the same 24 IDs and full descriptions from the packaged session catalog. The generated index includes a heading and occupies 4,720 bytes or 880 reference tokens. Only the conditional verification rule still names a specific skill in each role body. A role can load any known ID directly. The catalog grants no privileges.

| Role | Before index | With index | Added tokens |
|---|---:|---:|---:|
| Lead | 2,185 | 2,984 | 799 |
| Investigate | 1,929 | 2,741 | 812 |
| Architect | 2,000 | 2,774 | 774 |
| Apply Fast | 2,034 | 2,843 | 809 |
| Apply Deep | 2,016 | 2,787 | 771 |
| Quality | 2,013 | 2,792 | 779 |

Reproduce with the same tokenizer and method above, appending the exact output of `session_skills::index()` to the revised guidance. Counts cover one packaged role at a time. Full skill bodies, runner-specific instructions, host handoffs and cached usage are separate. The [Spanish guide](../../../docs/prompts-es/prompts/habilidades.md) includes both the translation and the generated original.

Search evidence records the first 32 distinct ordered result lists per attempt in local session events under `instruction:search:v1:`. Each list contains at most eight IDs and may be empty. Identical lists collapse, even when the original queries differ. The record omits query text. Delivery receipts still reflect only successful loads. Neither source establishes intent, rejection, compliance or native filesystem use. An agent can now choose from the index without making a search call.

The original host failed the role, runner and search evidence checks. The revised fixtures verify one complete index per prompt, separation of searches and loads, revocation, input privacy, bounded storage, ownership and historical reopening. The implementation digest using the same method above plus session_mcp/coordination.rs and session_tasks/ledger.rs is `9281644e3a3cacc16cb4490a7d15b2abe92740e993995977e28a35f4e9efd336`.

For this revision, `cargo test --locked -p deck2` passed 997 tests across 17 suites in 223 seconds including compilation, with 13 ignored. The release script `scripts/build.sh` completed in 91 seconds with Bun 1.4.0 and 11 compiler warnings. The macOS arm64 executable was checked for the three embedded assets, the index heading, search event prefix, signature and build identity. A same-filesystem atomic replacement installed build `590a4d53-f871-4076-9904-65a3a759592c`. The PATH executable matched the project release byte for byte. Both running processes retained their start times. Live model selection remains unmeasured until the host restarts and new tasks run.
