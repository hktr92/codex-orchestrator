# Approved architecture decisions

Owner approved D1–D12 with D10 amended to require Fiscally migration rather than dual-format compatibility. The decisions below govern v0.1. [B0 owner review (R1–R7)](B0-owner-review.md) is approved and refines D2, D8, D11 and D12; its decisions supersede unresolved proposals in the B0-0001 research record. Other proposed implementation details remain subject to task-level research and owner review.

B0's researched runtime-client choice is recorded separately in [B0-runtime-client.md](B0-runtime-client.md); it refines D2/D11 for implementation and does not amend the approved decisions.

## D1 — Single Rust crate

Library plus binary, Rust 2024; split only on demonstrated need.

## D2 — Agent runtime boundary

Codex first, provider-specific protocol isolated. No universal plugin framework. Refine the contract with a second real adapter.

## D3 — Local SQLite

State per Git repository in its common Git directory, shared by worktrees. Explicit migrations, transactional updates and reconciliation.

## D4 — Repository configuration

Versioned orchestrator.toml and canonical Markdown specifications. Exact schema follows implementation evidence.

## D5 — Workspace strategies

Existing checkout and batch worktree. Workspace is a first-class local execution context, distinct from project, task and agent session; stable identity/path and Git context support later TUI/desktop. No remote execution in v0.1.

## D6 — Sequential execution

One active execution per repository initially; enforce repository-wide exclusion across worktrees and both runners.

## D7 — Deterministic policies

No orchestration LLM. Bounded policy decisions based on runtime events, outcomes, validation and resource evidence.

## D8 — Explicit integration

Amended by owner after B0-0001: the runner publishes batch branches and creates/reuses one draft PR per batch; the Python bootstrap now owns scoped staging/commit and push after independent checks (owner amendment after B0-0002); Rust retains that responsibility and owns PR management (R4). In either case independently validate the exact committed result before publishing each successful task. Push a new batch branch on worktree creation; if it has no commits ahead of the base, defer PR creation until the first validated commit. Never push directly to main, force-push, automatically mark ready, approve or merge. Human review and merge remain mandatory. Preserve validated ancestry or explicitly revalidate. Publication failure is distinct from task validation failure; retry publication without re-running the model. Python automatically pushes validated batch HEADs; initial branch publication and draft PR creation remain manual until the Rust implementation. Existing dirty changes require explicit owner authorization; retry push via --publish-only without model spend.

## D9 — Self-hosting

Use Python through B2. Cut over to an installed Rust binary outside the managed checkout after parity and migration gates; retain Python fallback without simultaneous execution.

## D10 — EPS compatibility and Fiscally migration

EPS task.py is the refined behavioral baseline. Fiscally task.py is a prototype, not a second compatibility target. Use one canonical task format and migrate active Fiscally work into it; preserve docs/issues/ as historical archive, not an active task source. Migrate by explicit review, preserving IDs, provenance, applicable dependencies and acceptance criteria; never mark archived work validated without evidence. Project-specific preflight and validation remain configurable, not hardcoded into engine. Existing checkout and batch worktree remain supported; no required Fiscally-specific parser.

## D11 — Runtime transport

Codex App Server subprocess, JSON-RPC over stdio. No daemon or remote runtime service for v0.1. B0 owner review R1/R2 confirms a minimal external Rust JSONL client using Tokio, Serde/serde_json and tracing, not SDK bridges or upstream internal crates. Apply R3/R5/R6/R7 for explicit sandbox/approvals, compatibility checks, transport safety and owner-only live smoke.

## D12 — Validation evidence

Independent deterministic validation tied to exact code, specification and effective validation-policy revision. Distinguish agent success, validated result, integration and human acceptance. Unknown or stale evidence is not success.

Record future amendments explicitly; do not silently override these decisions in implementation.
