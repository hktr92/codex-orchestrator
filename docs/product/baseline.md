# Product baseline v0.1

Status: agreed direction; detailed planning pending.

The orchestrator coordinates existing coding agents. It does not contain its own LLM. Human-approved, versioned task specifications are canonical. Task selection, dependency handling, retry policy, resource limits and validation are deterministic and auditable.

## MVP direction

- Replace the EPS Python runner with a Rust executable using Codex App Server.
- Discover tasks, check dependencies, prepare worktrees and run preflight before model spend.
- Persist task executions, agent sessions, attempts, validation evidence and usage telemetry.
- Resume a known session or start a new one against existing workspace state; never resume global last.
- Independently validate the exact result; distinguish validated, integrated and accepted.
- Record specification and policy revisions; detect changed specs explicitly.
- Use structured agent outcomes with bounded recovery, adaptive effort and usage-aware scheduling.
- Expose human approval and intervention; pause on missing inputs or exhausted resources.
- Report time, usage, outcomes and validation evidence; unknown values are not zero.

Initial user: this repository, then Fiscally. Keep sequential execution initially. Measure resources per accepted task, not only per attempt.

## Deferred

Additional agents (Claude, Devin, Gemini), cross-agent routing/review, concurrent execution, batch PR automation, advanced benchmarking, TUI/desktop, multi-project, distributed execution and cloud hosting. No automatic main merge or nested agent swarms.

Working title is provisional. Feature priorities and implementation milestones will be refined during planning.
