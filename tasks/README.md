# Task specifications

Current queue: B3 (see ../docs/plans/B3-autonomous-execution.md). B0–B2 remain canonical historical task specifications. B4 is not queued.

The installed Rust runner reads the configured tasks directory, scanning top-level Markdown task files except README.md. Each filename begins with its uppercase task ID (uppercase alphanumeric prefix and four-digit sequence). Frontmatter is JSON enclosed in --- delimiters. See ../examples/task-template.md for an example.

Metadata: id, codex (optional model and effort overrides within the object), depends_on, preflight and validation argv arrays. Supply all array fields; the effective validation list must be nonempty. Use the actual installed parser as authority. Keep drafts outside tasks/. Each prefix selects a shared batch branch/worktree. Cross-batch dependencies require integrated ancestry and current successful evidence. Model/effort can be explicitly overridden within advertised runtime capabilities.

Canonical task body: context, objective, scope, constraints, implementation stages, acceptance criteria, validation, Definition of Done and execution report. Report actual results; local automated validation is not human acceptance. Never modify active task specs or verification records to force success. The installed B2 runner requires explicit candidate admission; planned B3 features are not yet available in that binary.
