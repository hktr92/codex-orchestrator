# Task specifications

No executable tasks exist yet. Planning will populate this directory.

The bootstrap runner scans top-level *.md except README.md. Each filename starts with its uppercase task ID (e.g. ORCH-0001-example.md). IDs match an uppercase alphanumeric prefix and four-digit sequence. Frontmatter must be JSON enclosed in --- delimiters; JSON is a YAML subset. See ../examples/task-template.md for a non-queued example.

Required metadata: id, codex.model, codex.effort, nonempty validation (argv arrays). Optional depends_on and preflight (argv arrays). The bootstrap runner does not implement a document-status filter. Keep drafts outside this directory until approved. Model ID and effort must be supported by the installed CLI; do not assume the example is valid.

Body: context, objective, scope, out-of-scope, constraints, implementation stages, acceptance criteria, validation, Definition of Done and execution report. Dependencies must refer to existing tasks. A prefix selects the shared batch worktree. Cross-batch dependencies require integration preserving validated ancestry.
