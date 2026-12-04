---
{"id":"B1-0003","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B1-0001"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Git workspace and preflight

## Context and scope

Read AGENTS.md, docs/plans/B1-single-task-execution.md, D1–D12, R1–R7 and relevant existing code. Build only this task; later tasks own their listed functionality. Preserve prior behavior and public contracts unless a documented fix is necessary.

## Implementation and acceptance criteria

Implement Git CLI-based discovery of repository/common dir/base ref and first-class workspace identity. Batch worktree strategy is the B1 primary implementation: reuse correct branch/worktree or create from configured local base (default main), safe sibling location consistent with EPS; parse NUL-delimited git worktree list, validate branch names/paths, reject conflicts, stale/missing paths, symlink escapes, unrelated edits and wrong branch. No destructive reset, checkout of a branch already checked out, forced deletion, automatic merge or remote operations. Support existing-checkout configuration with clean-state/branch verification or explicitly reject unsupported execution until B4; do not silently use wrong mode. Preserve ancestry and exact task bytes compared to source spec. Workspace identity must not be just task ID.

Run effective preflight argv in exact workspace, no shell interpolation; capture status/duration and bounded output, fail before runtime/model on nonzero, spawn failure, timeout, changed HEAD, dirty state or spec mismatch. Allow explicit shell argv only as configured. Provide deterministic fake Git/temp repository tests for path spaces, reuse, branch conflicts, dirty/missing worktrees, preflight success/failure, identity and spec mismatch. Lock is acquired by execution caller from B1-0002; don't duplicate state mechanisms.

Acceptance: tests prove workspace safety and non-destructive failure; preflight cannot trigger agent or manufacture success; no push, PR, scheduler or broad workspace cleanup in B1.

## Definition of Done

Implement the specified behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Report files changed, actual checks/results and limitations. Host runner independently validates, commits and publishes its own batch branch.
