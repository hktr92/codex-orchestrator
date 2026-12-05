# Engineering instructions

Read the selected task specification, relevant approved product and architecture documentation, and applicable rules in .agents/rules/. Use .agents/skills/ where relevant.

Task specifications are canonical and versioned. Implement only the assigned task and its acceptance criteria. Do not invent product decisions or silently broaden scope. Report ambiguity, blockers, remaining work and actual evidence.

Keep the bootstrap task.py functional until the Rust replacement has demonstrated parity. Never invoke task.py, Codex or nested coding agents from a worker. Do not modify the active runner, its validation records or active task specification to manufacture success.

Use a single Rust crate with library and binary initially. Prefer explicit deterministic behavior, typed boundaries, isolated tests, no speculative abstractions. Codex-specific protocol details belong in its adapter. Do not add a separate LLM, daemon, cloud service or additional runtime without an approved task.

Run task-specific checks and the repository validation gate. Do not weaken tests to make them pass. Report exact commands and unexecuted checks. Workers leave scoped changes for host validation, commit and push; do not stage or commit on your own. The Python bootstrap and future Rust runner own Git operations. Human review and merge remain explicit; batch publication follows the workflow below. Preserve unrelated user edits, credentials and local state.

Approved decisions: docs/decisions/README.md and docs/decisions/B0-owner-review.md (R1–R7, approved after B0-0001). Roadmap: docs/product/roadmap.md. Current batch: docs/plans/B2-runner-parity.md. B1 evidence: docs/plans/B1-single-task-execution.md. B0 evidence: docs/research/B0-owner-smoke.md. EPS is the compatibility baseline; Fiscally migrates to canonical tasks, retaining docs/issues/ as archive. Read only relevant authorities. Fake runtime processes and non-agent version/help/schema commands are allowed for B0; real model smoke is owner-only, never nested in a worker or automated validation.

## Batch publication workflow (owner amendment to D8)

- When the runner creates a batch worktree, publish its batch branch to the configured remote and create/reuse a single draft PR targeting the configured base branch. If the branch has no commits ahead of base, publish the branch and defer PR creation until the first validated task commit.
- Each successful task, including one selected by task.py next, must produce a clean scoped local commit after task checks. The Python bootstrap now owns staging, commit and push after checks (owner amendment after B0-0002); the Rust runner retains this responsibility (R4). The runner independently validates that exact committed result before publishing it. Do not blanket-stage unrelated user changes or commit failures as completed work. If validation fails, preserve local progress and report the blocker.
- Push the validated batch branch after each successful task, updating the same PR. No force-push, direct push to main, automatic approval, ready-for-review transition or merge. A publication failure must not invalidate successful local validation or trigger another model run; retry publishing separately.
- Publication belongs to the host runner, not the coding agent. Do not broaden agent sandbox access to Git common metadata merely to enable commits. Workers must not invoke git push, gh pr create, task.py or nested agents. Python now pushes validated commits; initial branch publication and draft PR creation/reuse remain owner-managed until the Rust implementation. For a dirty pre-existing worktree, inspect changes and explicitly authorize with --validate-only --commit-existing; --publish-only retries a failed push without model usage. Human review and merge preserve validated ancestry.
