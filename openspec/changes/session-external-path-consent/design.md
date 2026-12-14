# Design

## Current decision

Use the existing native operation and role policy for eligible paths regardless of which project directory contains them. Remove the external consent branch from new requests. Do not synthesize user approvals or grant the provider permanent permissions. Resolve valid absolute paths and explicit relative paths against the actual working directory. Keep authoritative target checks, sensitive runtime state protections, and validation of inconsistent, missing or unsafe input. Permit normal bounded reads, directory operations and authorized edits where supported. Avoid using the old project-relative path check as a fallback for a valid external request. Preserve ordinary authorization for actions requiring review independently of location.

Keep old decisions readable without treating them as authority for another action. Avoid orphan prompts and never replay a previous call during restart. Preserve the host's trust, role, cancellation, protected Git, shell, editor and provider boundaries. Evaluate native runner paths individually. A runner's own isolation can limit access independently of Deck. No change to Review save, arbitrary shell execution, project identity, or global provider configuration.

## Cross-runner application

The policy covers every admitted runner, Lead and eligible member. Audit both native request handling and host-supplied launch policy. For each supported, verifiable file operation, remove location-only rejection consistently at admission and release. Confirm actual request schemas before changing a native contract. Preserve independent operation review, explicit provider denies, role profiles, trust, assignment scope, and pinned identities. Do not widen a whole shell or make a drive writable to let one file through.

- Codex has independent command, patch and capability requests. Support explicit bounded file endpoints outside the root without making a project-wide grant cover external targets or changing command approval. Keep unrestricted roots and ambiguous permissions outside automatic decisions.
- Connected OpenCode has an additional location permission and effective tool rules. Separate the extra location gate from the underlying operation, honor explicit denies and keep read-only role capabilities narrow. A scoped investigator still requires a concrete assignment.
- Recheck Antigravity and Claude Lead and member flows, including independent review and release. Linux member visibility uses a private mount namespace. If a safe target-specific operation is possible, use it without exporting the whole host or its credentials. Explicitly identify operations that require a provider or isolation change beyond path admission.
- Review saves, uploads and indexing are independent data surfaces. They do not become runner file APIs. Pi is not an admitted runner.

## Historical consent design, superseded for new requests

## Baseline
At 2dd3d7d4, projects.rs binds execution to the session project. agy_member.rs checks request, tool, attempt and session identity, then agy_approval.rs enforces project containment. claude_member.rs also checks workspace permits before replying. The general consent policy in permission_policy.rs binds decisions to an actor. Keep those checks and existing ordinary grants intact.

## Authority
Classify the validated native request at the point Deck knows the caller, tool, access class and all path evidence. Preserve current in-project behavior. A recognized request blocked solely by external containment can seek approval. Do not convert arbitrary validation failures, commands, MCP names or missing relative files into approval requests. Resolve explicit paths against the actual working directory. Verify normalized component boundaries and target type, constrain symlinks, reject ambiguous aliases, unsafe locations and inconsistent evidence. For creation, require a known parent and a safe exact leaf. Never infer a directory grant from a file request. Preserve independent provider and platform restrictions.

The decision must identify the canonical file or directory, access class and session scope to the user, using existing authenticated decision delivery and resolution. The client cannot supply grant material. Keep the originating approval actor-bound. Store the resulting narrow path capability separately from automatic command permissions, keyed by session, project binding and trust lifecycle, canonical target, type, stable identity and access. Use existing durable store conventions and additive lazy persistence. Never infer permission from history text, imported sessions or a runner's answer. Reopening must retain valid approvals. Invalidate grants on trust revocation or session deletion. No bearer values, file contents or raw tool payloads in diagnostics.

## Delivery and recovery
Reuse a matching grant only after validating current authority independently for each caller. Coalesce equivalent pending requests, release store locks while waiting, process cancellation and control traffic, and recheck live identity and target before each native reply. Do not issue a persistent provider grant. Denial, stale state and cancellation must not turn into authorization. Do not replay interrupted messages, edits or tool calls. Leave unrelated tasks and drafting available. A rejected read should permit a partial report when the provider can continue.

## Integration and limits
Cover the Antigravity member ACP path and equivalent Deck-mediated file boundaries, including Claude. Inventory Lead and other runner behavior. Keep existing explicit provider approval flows where they already satisfy the requirement. Do not parse arbitrary shell commands as file requests, grant filesystem-wide privileges, disable sandboxing or promise access a runner cannot deliver. Verify the host decision and the actual runner reply using hermetic fixtures. Document any provider limits and residual authorization-to-use races.
