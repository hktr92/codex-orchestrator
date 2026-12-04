---
{"id":"B1-0002","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B1-0001"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Persistent execution state and migrations

## Context and scope

Read AGENTS.md, docs/plans/B1-single-task-execution.md, D1–D12, R1–R7 and relevant existing code. Build only this task; later tasks own their listed functionality. Preserve prior behavior and public contracts unless a documented fix is necessary.

## Implementation and acceptance criteria

Implement repository-scoped SQLite with explicit migrations, foreign keys, transactional state changes and durable timestamps. Separate project/workspace identity, task revision, execution, attempt, runtime session, provider turn, and validation evidence. Store actual IDs and nullable usage snapshots (last vs cumulative, never sum repeated totals); reporting/aggregation belongs in B2. Minimal typed status transitions prevent agent completion being treated as validated. Unknown and interrupted states are distinct; no automatic recovery or replay. Record effective model/effort, policy, task revision, code HEAD and validation evidence provenance. Provide narrow repository methods needed by B1; no generic ORM or service.

Resolve Git common dir robustly across worktrees. Use a separate Rust database (e.g. orchestrator-task-state/runtime.sqlite3) alongside legacy usage.sqlite3, never alter or import legacy tables until B2. Implement POSIX flock exclusion interoperable with Python's exact orchestrator-task-state/runner.lock, held for all mutating executions from admission through finalization; don't delete or replace lock file. Document unsupported platforms explicitly. Migrations idempotent and reject newer unknown versions; test rollback, foreign keys, reopen persistence, cross-worktree same DB/lock, and contention using independent processes (including Python flock fixture). Read-only operations must not mutate evidence. Do not invoke task.py.

Acceptance: offline SQLite fixtures demonstrate durable linked records, legal/illegal transitions, unknown values, transactional failure, migrations and exclusion; existing Python runner and validation records untouched.

## Definition of Done

Implement the specified behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Report files changed, actual checks/results and limitations. Host runner independently validates, commits and publishes its own batch branch.
