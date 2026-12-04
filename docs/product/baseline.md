# Product baseline v0.1

Status: approved direction; see [roadmap](roadmap.md), [feature registry](feature-registry.md), and [decisions](../decisions/README.md).

The orchestrator coordinates existing coding agents. It has no orchestration LLM. Human-approved versioned specifications are canonical; scheduling, policies, resource decisions and independent validation are deterministic and auditable.

## MVP

- Replace refined EPS Python runner with a headless Rust executable using Codex App Server.
- Discover canonical tasks, check dependencies, prepare local workspaces and run preflight before model spend.
- Persist execution, session, attempt, turn, validation evidence and usage. Recover explicitly scoped sessions or continue in a new one.
- Distinguish agent completion, validated result, integration and human acceptance.
- Track specification and policy revisions; detect changed specs and stale evidence.
- Support structured outcomes, bounded recovery, adaptive effort, resource-aware scheduling and human intervention.
- Report actual usage, time and outcomes; unknown is not zero. Measure resources per accepted task.
- Publish validated batch commits and create/reuse one draft PR per batch; human review and merge remain explicit.
- Self-host after B2, then migrate and dogfood in Fiscally.

EPS is the refined runner baseline. Fiscally's old runner is a prototype; migrate active tasks into the new canonical format and preserve docs/issues/ as archive. No separate compatibility parser is required. Both existing checkout and batch worktree remain approved workspace modes. Project-specific preflight/validation remain in project configuration or scripts.

## Deferred

Additional runtimes, cross-agent routing/review, concurrent execution, advanced PR lifecycle automation, advanced benchmarking, TUI/desktop, multi-project, distributed execution and cloud hosting. No automatic main merge or nested agent swarms. Working title is provisional.
