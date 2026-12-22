# How to check delegated skill delivery

Issue #40 asks whether relevant guidance reaches the intended member. A small number of loads can be normal. Deck supplies the role instructions, skill guidance and a catalog at startup. A search returns candidate metadata. The workspace shows successful explicit packaged loads for that attempt. It does not list searches, startup instructions or guidance obtained elsewhere.

## Findings

In the controlled matrix, both adapters presented the expected catalog and tools. Delivery records and workspace entries matched the requesting attempt before and after reopening storage. No successful load disappeared from the projection. No product change or additional forced loads are warranted by those results.

Two live investigations supplied additional evidence. A Codex investigator explicitly asked to use `debugging-and-error-recovery` reported receiving it. An Antigravity investigator received no skill ID from the Lead. Its first broad search returned three candidates without the debugging guide. A subsequent search for “debugging root cause trace competing explanations” found that guide. The investigator reported loading it and `using-agent-skills` and compared the two adapter paths. This illustrates how search terms affect discovery. A report of use cannot independently prove that guidance changed a model's behavior.

## Reproduce the checks

Use the project's pinned toolchain, Python 3.11 or newer and the standard browser assets. On macOS use a short canonical temporary directory as in CI. The Antigravity fixture targets the macOS host-context launch. Linux uses a different isolated home and mount layout.

```sh
bun run build
cargo test --locked -p deck2 --lib -- skill_conformance_tests:: \
  selected_skill_delivery_is_attempt_scoped_and_revoked_live \
  packaged_skill_projection_keeps_receipts_and_retries_distinct \
  readonly_quality_consumes_scoped_skill_without_native_approval \
  lead_roster_and_delegate_inventory_follow_admitted_assignments
bun test frontend/src/skills-loaded.test.tsx
```

The two conformance tests use the actual Codex and Antigravity member adapters with scripted peers for the read-only `quality` and writable `apply-fast` roles. Each adapter runs the following three scenarios per role, for 12 cases on macOS.

| Assignment | Expected record for the member attempt |
| --- | --- |
| Lead names `deck-verification` | The peer receives the packaged body directly. A single matching delivery appears without a search. |
| Lead requests systematic debugging without naming an ID | Search alone leaves the loaded list empty. An invalid resource and an unknown ID are rejected. The subsequent successful load shows only `debugging-and-error-recovery`. |
| Routine completion | No search or load is required. The attempt has no delivery and no loaded entry. |

The peers compare the received content with the reported SHA-256 digest. The harness checks the digest against the package, captures the live projection and reopens the database to check ownership again. The Lead receipt must remain free of member deliveries.

## Limits and next diagnostic step

These tests establish the delivery path for fresh attempts. They do not measure autonomous selection rates or cover Claude, OpenCode or Linux Antigravity. Antigravity sends the startup instructions on session creation. A resume request reuses the native session without resending that block. The Codex writable-member elicitation fallback also differs from the normal read-only tool configuration. Neither difference established a missed delivery in this sample.

For a suspected omission, compare the assignment, startup catalog, search candidates, successful tool response, stored delivery and workspace entry for the exact same task and attempt. Record the first mismatch. Keep prompt contents, tool credentials and private files out of the report.
