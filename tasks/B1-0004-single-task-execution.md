---
{"id":"B1-0004","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B1-0002","B1-0003"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Single-task execution lifecycle

## Context and scope

Read AGENTS.md, docs/plans/B1-single-task-execution.md, D1–D12, R1–R7 and relevant existing code. Build only this task; later tasks own their listed functionality. Preserve prior behavior and public contracts unless a documented fix is necessary.

## Implementation and acceptance criteria

Wire the B1 pieces to run one explicit task via the existing Codex adapter, with a narrow injectable runtime boundary sufficient for deterministic fake-process tests. No scheduler or separate LLM. Require project config and selected task, acquire shared lock, validate workspace/spec and preflight, check runtime compatibility and requested model/effort, record execution and attempt before side-effecting requests, persist session/turn IDs when known, then consume correlated events. Construct prompt from canonical spec and AGENTS instructions; agent leaves scoped edits, never stages/commits/pushes or runs nested agents. Explicit workspace-write/approval/network policy per R3; unattended safe default, interactive only when explicitly selected and supported. Reuse adapter safeguards for unknown outcomes, historical notifications and cancellation. Persist usage snapshots with IDs; never count historical snapshots as new turns.

Track provider terminal status separately from task outcome. Handle required input cancellation, unsupported critical events, missing terminal evidence, transport failures, definitive failure and user interruption conservatively. No blind retries; preserve workspace and known session evidence, bounded shutdown. Do not report validation or integration success at this stage. Design the CLI so until B1-0005 it reports agent-completed/unvalidated explicitly and cannot mistake that for accepted task success. Dependency scheduling and reconciliation remain B2; do not start a real dependent task based on missing evidence (fixture may use dependency-free task). Do not invoke real Codex from a worker/test; inject fake executable, test the actual execution path. Preserve B0 agent doctor/models/probe.

Acceptance: fixture success persists distinct task/execution/attempt/session/turn, failures at admission/preflight never start runtime, unknown outcomes never replay, cancellation/blocked input cannot report success, lock and child lifecycle release safely. Include tests for effective policy and session isolation.

## Definition of Done

Implement the specified behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Report files changed, actual checks/results and limitations. Host runner independently validates, commits and publishes its own batch branch.
