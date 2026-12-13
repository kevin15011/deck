## Code Economy

Use this guidance when designing, implementing, or reviewing changes.

### Decision ladder before adding code

1. Check whether the standard library or platform already covers the need.
2. Check for a native feature in the framework or project.
3. Check whether an existing dependency safely handles it.
4. Look for a direct, localized solution.
5. Only then write the minimum testable, maintainable code needed.

### Avoid unnecessary complexity

- Avoid unrequested abstractions, avoidable dependencies, just-in-case boilerplate, speculative wrappers, and fragmentation to make a change appear smaller.
- Prefer deleting code where possible, reusing existing patterns, making localized changes, using clear names, and proving required behavior at stable boundaries. Follow the applicable verification guidance.

### Requirements that override size

- Meet the spec, design, and explicit user requirements in full.
- Preserve input and trust-boundary validation, authentication and authorization, secret handling, injection prevention, and data security, including encryption and access control where needed.
- Preserve graceful degradation, informative errors, and accessibility, including ARIA, keyboard navigation, and screen-reader support where applicable.
- Preserve sufficient test coverage and code that others can understand and modify. Retire required tests only with evidence and user approval.
- When a smaller solution would compromise any of these, choose the complete solution and document the quality override in the applicable artifact or report.

### Advisory budgets

- Briefly justify scope in the applicable artifact or report when estimated changes exceed 400 lines, touch four or more files, add dependencies or abstractions, change security, data, or API boundaries, or involve a complex feature.
- Use these signals to inform review. They impose no hard limits or runtime gates on lines, files, or diff size.
