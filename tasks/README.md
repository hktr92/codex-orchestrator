# Task specifications

Current queue: B0 (see ../docs/plans/B0-agent-runtime.md). Future batches are not queued.

The bootstrap runner scans top-level *.md except README.md. Each filename starts with its uppercase task ID. IDs match an uppercase alphanumeric prefix and four-digit sequence. Frontmatter must be JSON enclosed in --- delimiters; JSON is a YAML subset. See ../examples/task-template.md for a non-queued example.

Required metadata: id, codex.model, codex.effort, nonempty validation (argv arrays). Optional depends_on and preflight (argv arrays). Bootstrap runner has no status filter; keep drafts outside tasks/. The owner may override model/effort to match installed CLI. Each prefix selects a shared batch branch/worktree. Cross-batch dependencies require integration preserving validated ancestry.

Canonical task body: context, objective, scope, out-of-scope, constraints, implementation stages, acceptance criteria, validation, Definition of Done and execution report. Report actual results; local automated validation is not human acceptance. Never modify active task specs or verification records to force success.
