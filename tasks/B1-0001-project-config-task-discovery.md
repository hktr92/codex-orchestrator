---
{"id":"B1-0001","codex":{"model":"gpt-6-luna","effort":"medium"},"depends_on":["B0-0005"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Project configuration and canonical task discovery

## Context and scope

Read AGENTS.md, docs/plans/B1-single-task-execution.md, D1–D12, R1–R7 and relevant existing code. Build only this task; later tasks own their listed functionality. Preserve prior behavior and public contracts unless a documented fix is necessary.

## Implementation and acceptance criteria

Define a small versioned orchestrator.toml schema and typed project/task models; document an example with safe defaults, canonical repository-relative task directory, base branch and remote, batch-worktree strategy, model/effort defaults, network=false, explicit approval mode, command argv arrays and bounded runtime settings as needed. Explain precedence between task metadata, project defaults and explicit CLI overrides. Reject unknown schema versions and invalid/unsafe paths, empty commands and invalid settings; never silently expand permissions. No secrets in config.

Discover top-level tasks/*.md (excluding README.md), parse the existing EPS JSON frontmatter unchanged, validate filename/id, unique IDs, model/effort, nonempty validation, known dependencies and self-dependencies. Preserve exact file bytes and a stable content digest (document algorithm); deterministic ordering. Do not invent a second task dialect or require changes to existing B0/B1 specs. General cycle detection and scheduling remain B2. Resolve effective ordered preflight/validation argv and policy deterministically; document composition. Add minimal read-only CLI for config/task inspection, preserve agent CLI. Include a root orchestrator.toml suitable for this repo, but task.py remains unchanged.

Acceptance: parse all real queued tasks, fixture valid/invalid configs, duplicate/unknown/self deps, malformed metadata, paths escaping root and stable revision evidence. Read-only inspection does not create state, workspace or model calls. Document exact config and CLI contract.

## Definition of Done

Implement the specified behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Report files changed, actual checks/results and limitations. Host runner independently validates, commits and publishes its own batch branch.
