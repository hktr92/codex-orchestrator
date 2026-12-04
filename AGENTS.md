# Engineering instructions

Read the selected task specification, relevant approved product and architecture documentation, and applicable rules in .agents/rules/. Use .agents/skills/ where relevant.

Task specifications are canonical and versioned. Implement only the assigned task and its acceptance criteria. Do not invent product decisions or silently broaden scope. Report ambiguity, blockers, remaining work and actual evidence.

Keep the bootstrap task.py functional until the Rust replacement has demonstrated parity. Never invoke task.py, Codex or nested coding agents from a worker. Do not modify the active runner, its validation records or active task specification to manufacture success.

Use a single Rust crate with library and binary initially. Prefer explicit deterministic behavior, typed boundaries, isolated tests, no speculative abstractions. Codex-specific protocol details belong in its adapter. Do not add a separate LLM, daemon, cloud service or additional runtime without an approved task.

Run task-specific checks and the repository validation gate. Do not weaken tests to make them pass. Report exact commands and unexecuted checks. Make a clean scoped local commit only after validation, or leave changes uncommitted with an explicit blocker. Human review and merge remain explicit; batch publication follows the workflow below. Preserve unrelated user edits, credentials and local state.

Approved decisions: docs/decisions/README.md. Roadmap: docs/product/roadmap.md. Current batch: docs/plans/B0-agent-runtime.md. EPS is the compatibility baseline; Fiscally migrates to canonical tasks, retaining docs/issues/ as archive. Read only relevant authorities. Fake runtime processes and non-agent version/help/schema commands are allowed for B0; real model smoke is owner-only, never nested in a worker or automated validation.

## Batch publication workflow (owner amendment to D8)

- When the runner creates a batch worktree, publish its batch branch to the configured remote and create/reuse a single draft PR targeting the configured base branch. If the branch has no commits ahead of base, publish the branch and defer PR creation until the first validated task commit.
- Each successful task, including one selected by task.py next, must produce a clean scoped local commit after task checks. The runner independently validates that committed result before publishing it. Do not blanket-stage unrelated user changes or commit failures as completed work. If validation fails, preserve local progress and report the blocker.
- Push the validated batch branch after each successful task, updating the same PR. No force-push, direct push to main, automatic approval, ready-for-review transition or merge. A publication failure must not invalidate successful local validation or trigger another model run; retry publishing separately.
- Publication belongs to the host runner, not the coding agent. Workers must not invoke git push, gh pr create, task.py or nested agents. Until runner publication is implemented, the owner performs push and PR creation manually. Human review and merge preserve validated ancestry.
