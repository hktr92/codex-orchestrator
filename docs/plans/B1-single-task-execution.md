# B1 — Single-task execution

Status: queued after owner-authorized B0 smoke and formatting follow-up. Run cumulative validation on clean updated main before starting. Python remains the bootstrap runner through B2. Rust B1 executes one explicitly selected fixture task; no production cutover.

Authorities: AGENTS.md, ../decisions/README.md (D1–D12), ../decisions/B0-owner-review.md (R1–R7), ../architecture/baseline.md, ../product/roadmap.md, ../research/bootstrap-runner.md, ../research/B0-owner-smoke.md.

| Task | Effort | Scope |
| --- | --- | --- |
| B1-0001 | medium | Project configuration and canonical task discovery |
| B1-0002 | high | Persistent execution state, migrations, shared exclusion |
| B1-0003 | high | Git workspace and preflight |
| B1-0004 | high | Single-task lifecycle with runtime boundary |
| B1-0005 | high | Independent validation, host-owned commits and exact evidence |

All use gpt-6-luna; model availability checked by the runtime. Dependencies follow the roadmap. Keep contracts small and evolve them across these tasks; don't implement future tasks early. Existing B0 diagnostic CLI and fake tests remain operational.

## Exit gate

A fake-runtime fixture repository exercises a complete explicitly selected task from config/discovery through workspace preparation, preflight, persisted execution/turn records, host commit and independent validation of exact HEAD. Negative tests prove no model start on preflight failure, no duplicate execution under Python-compatible lock, no commit on failed validation, no success on unknown turn outcome, no unrelated staging, no validation evidence for a failed or changed commit. No live agent invocation, automatic remote publication, scheduler, legacy migration, recovery/retry engine, or TUI in B1. D12 evidence includes exact spec bytes and resolved validation-policy revision. B2 adds DAG, recovery, reporting, legacy import, remote publication and cutover. Human reviews and merges the batch preserving ancestry.
