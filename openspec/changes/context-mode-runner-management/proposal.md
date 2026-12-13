# Reconcile Context Mode across Deck runners

An external plugin upgrade can remove the executable named by an older setup while leaving the plugin enabled. An operator needs to know which integration will run on the next turn and what is still in use by an active turn.

Extend the existing Settings integration and native launch paths. Use one lifecycle policy for discovery, intent, safe local repair, verification, and runtime retirement. Each runner remains responsible for its own supported package, registration, and trust mechanisms. Evaluate the same boundaries for Codebase Memory, RTK, and Playwright. Preserve each tool's distinct capabilities and permissions.

The earlier brief records historical behavior. This change introduces explicit reconciliation on Refresh and safe automatic handling of external drift. Opening Settings remains passive. Never infer permission to install packages, approve hooks, or remove third-party configuration from a status query.

## Evidence required before implementation

Trace the Settings and dispatch paths, compare declared and effective registrations, and identify the source of each incident symptom separately. Record unsupported or unobserved behavior explicitly. Establish the architecture and migration rules before editing production code.

## Completion

After an external update removes a previous release, a new eligible turn must use the current verified integration or explain a bounded degradation. Existing turns retain their authority checks, identity, queued work and durable evidence. A second reconciliation of unchanged state makes no additional edits.
