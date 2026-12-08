# v0.1 implementation roadmap

Approved direction; detailed specifications are authored one batch at a time. The 21 tasks below are planning slots, not proof of implementation. B0–B2 are implemented and merged; owner-approved B2 historical migration and readiness gate passed on 7f6a1ac. B3 is queued for controlled first real Rust execution; B4 remains planning slots. B0–B2 used task.py; B3–B4 use the installed Rust host. Live native task execution/publication remains to be demonstrated. Replan subsequent batches after reviewing evidence rather than freezing unverified contracts.

## B0 — Agent runtime

| Task | Scope | Dependencies |
| --- | --- | --- |
| B0-0001 | Protocol research and architecture spike | — |
| B0-0002 | Async process lifecycle and JSON-RPC transport | B0-0001 |
| B0-0003 | Codex adapter, sessions, turns and streaming | B0-0002 |
| B0-0004 | Runtime controls, capabilities and owner smoke gate | B0-0003 |
| B0-0005 | Runtime review fixes and safety invariants | B0-0004 |

Exit gate: All B0 tasks including review fixes pass fake-server gates, review findings are resolved, and owner-run real smoke passes; approved protocol baseline and R1–R7 runtime policies.

## B1 — Single-task execution

| Task | Scope | Dependencies |
| --- | --- | --- |
| B1-0001 | Project config and canonical task discovery | B0-0005 |
| B1-0002 | Persistent execution state and migrations | B1-0001 |
| B1-0003 | Git workspace and preflight | B1-0001 |
| B1-0004 | Single-task execution lifecycle | B1-0002, B1-0003 |
| B1-0005 | Independent validation, host-owned task commit and evidence | B1-0004 |

Exit gate: Execute a fixture task, host-commit only scoped changes, persist evidence and validate the exact commit independently; workspace paths safe. No agent Git-metadata write exception merely to commit.

## B2 — EPS runner parity and self-hosting

| Task | Scope | Dependencies |
| --- | --- | --- |
| B2-0001 | Dependency graph and scheduler | B1-0005 |
| B2-0002 | Recovery and crash reconciliation | B1-0005 |
| B2-0003 | Logs, usage accounting and reports | B2-0002 |
| B2-0004 | Legacy SQLite import, batch publication and self-hosting cutover | B2-0001, B2-0003 |

Exit gate: Import legacy evidence with provenance; no simultaneous runners; install binary outside managed checkout; human review and cutover.

## B3 — Autonomous execution

| Task | Scope | Dependencies |
| --- | --- | --- |
| B3-0001 | Structured outcomes and revision awareness | B2-0004 |
| B3-0002 | Deterministic policies and adaptive effort | B3-0001 |
| B3-0003 | Resource budgets and rate-limit scheduling | B3-0002 |
| B3-0004 | Continuous execution, supervision and intervention | B3-0003 |

Exit gate: Bounded queue execution stops safely on missing resources, approvals, unresolved failures or human decisions.

## B4 — Fiscally migration and release

| Task | Scope | Dependencies |
| --- | --- | --- |
| B4-0001 | Existing checkout mode and workspace hardening | B3-0004 |
| B4-0002 | Fiscally migration and project validation hooks | B4-0001 |
| B4-0003 | Real Fiscally dogfooding and v0.1 release gate | B4-0002 |

Exit gate: Approved migration in Fiscally repository, archive docs/issues/, actual task execution with independent validation, recovery evidence and human acceptance.

## Invariants across batches

- Human approves batch specification, reviews and merges preserving ancestry. Runner-owned batch push and draft PR creation/reuse; publish only validated task commits after initial branch setup. No automatic main push/merge, force-push or nested agent calls from workers. Python now owns task commits and validated pushes; initial branch publication and draft PR creation remain manual until Rust publication (R4).
- Canonical format follows EPS task specifications, evolved deliberately; Fiscally docs/issues/ becomes archive. No parallel legacy parsers or mandatory support for its prototype CLI.
- Keep workspace identity separate from project and session. Support both approved local strategies by release; no UI-specific architecture in engine.
- Record exact evidence and unknowns. Keep fallback runner usable, migrate state explicitly and do not let Python and Rust execute concurrently.
- Resource controls must not claim hard in-flight limits unless runtime enforces them. No automatic paid/reset actions. Apply approved R3 explicit runtime policy, R5 compatibility gate and R6 bounded transport/recovery invariants; no blind retries after unknown remote outcomes.

No duration promise; estimate remaining work after B0 protocol evidence. Protect Fiscally delivery: if cutover is blocked, retain existing runner instead of expanding scope.
