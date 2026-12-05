---
{"id":"B2-0001","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B1-0005"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Dependency graph and deterministic task selection

## Context and scope

Read AGENTS.md, docs/plans/B2-runner-parity.md, D1–D12, R1–R7, B1 evidence, and relevant actual code. Build only this task; coordinate with documented later dependencies without implementing later features early.

## Implementation and acceptance criteria

Implement a deterministic graph over canonical Project tasks. Validate all edges, detect arbitrary cycles with useful cycle path, reject graph invalidity before any mutation or provider call. Expose task readiness, blocked reasons and sorted eligible IDs. Select exactly one next task, stable ascending ID among ready unvalidated tasks, matching EPS behavior where safe. Explicit task selection shares readiness checks; no scheduler loop, parallel runs or adaptive policies.

Use evidence queries behind a narrow state interface: current spec digest, current effective validation policy digest, successful native or explicitly revalidated historical evidence, reachable exact tested commit, and ancestor of the actual target branch HEAD (or configured local base if no branch). Cross-prefix additionally requires ancestry in local base or configured remote-tracking base; never infer integration from a PR number or branch naming. Verify Git failures distinguish no-ancestry from missing/unreadable refs; fail closed. Same-prefix verified ancestors are eligible even before merge. Re-evaluate current policy per task and reject stale/unknown evidence; B2-0004 adds legacy revalidation without changing scheduler safety. If a valid result already exists for a task in the intended ref, next must skip it. Handle pending candidates, unresolved states, and no-ready vs all-done distinctly. Readiness from planned target must be rechecked under shared lock after workspace resolution and before provider start; respect B1 candidate reservation. Publication failure will be represented separately by B2-0004; leave a narrow hook for publication readiness, not a placeholder framework.

Add read-only tasks status/plan and next --dry-run (exact CLI documented), read absent database without creating it, no migrations/lockfile/worktree/ref writes, no external model or remote fetch. Existing run --task and explicit next use same checks; next starts one selected task and returns agent-completed/unvalidated with bound candidate for human review, never reports validation success. Restore supported explicit model/effort override via actual advertised capabilities and record effective values; reject malformed/conflicting flags and unknown command usage. Keep agent diagnostics intact. No mandatory literal Python flag compatibility.

Acceptance: offline graph and real temporary Git fixtures cover cycles, diamond, deterministic tie break, stale spec/policy, missing commit/ref, branch absent, same-prefix and cross-prefix integration, already validated, unresolved workspace, invalid selection, no state writes in dry-run and recheck after selection. No fake success, no model start on dependency failure. Preserve B1 validation gate.

## Definition of Done

Implement behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken existing tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Use isolated temporary state and remotes. Report changed files, actual checks/results and limitations. Python host independently validates, commits and publishes its own batch branch. Do not implement B3 or B4.
