# B2 — EPS runner parity and self-hosting

Status: PR #5 merged at 7f6a1ac80a211a5c23ee955c6a903f84328a20ee. Owner-reported cumulative validation, installation, legacy import, 14 historical revalidations and all-done readiness passed. See ../research/B2-owner-cutover-evidence.md. Owner selected the Rust host for B3; the first real native task and GitHub publication are the remaining live confirmation. Python is retained as a fallback only; no further Python runs against this imported history.

Authorities: AGENTS.md; ../decisions/README.md (D1–D12); ../decisions/B0-owner-review.md (R1–R7); ../product/roadmap.md; ../architecture/baseline.md; ../research/bootstrap-runner.md; B1-single-task-execution.md; actual task.py and Rust code. Use actual legacy schema, not assumptions.

| Task | Effort | Scope |
| --- | --- | --- |
| B2-0001 | high | Dependency graph, readiness and deterministic single-task selection |
| B2-0002 | high | Explicit recovery/reconciliation, resume/continuation, interactive input |
| B2-0003 | medium | Durable bounded logs, usage, rate-limit observations and reports |
| B2-0004 | high | Legacy import, owner-admitted historical revalidation, publication, installed binary and cutover |

All use gpt-6-luna. B2 preserves the B1 trust model: one active mutating execution per repository, explicit candidate admission, no automatic semantic approval, exact validation evidence. "Parity" means equivalent useful operations, not a byte-for-byte clone of Python flags or weaker Python safeguards. Use the actual CLI as reference. No agent invocation from implementation workers or automated tests. No production cutover before owner approval.

## Decisions for implementation

- Keep run/next single-task; dry-run, task listing, reports and session inspection are read-only and do not create state or worktrees. No continuous queue, adaptive effort, budget enforcement or additional provider in B2.
- An explicit host review of the bound candidate precedes commit; next may return agent-completed/unvalidated and must not silently auto-admit. Expose concise candidate paths/diff inspection instructions, execution ID, and validation/publish commands. B3 may design explicit configurable automated scope admission separately; never infer semantic relevance from filenames.
- Dependency readiness requires matching current task spec and effective validation-policy revision, successful native or explicitly revalidated historical evidence, and Git ancestry. Same-prefix evidence must be ancestor of target batch; cross-prefix additionally integrated in configured base or its remote-tracking ref. Explain stale, missing, unmerged, unknown and blocked reasons; a remote-tracking ref is only locally observed, not proof of fresh remote state.
- Legacy SQLite rows preserve historical provenance and unknown values. They are NOT native exact-spec/policy evidence. For initial cutover, allow an owner explicitly to select historical task IDs/commits for revalidation against an exact clean integrated base HEAD containing the legacy verified commit and matching task spec bytes available from that commit. Re-run the current independent validation policy on that exact HEAD, bind new evidence to the tested HEAD, current spec/policy, owner attribution and legacy source row. Do not copy historical exit codes as new evidence, invent agent execution/turn records, or waive D12. If policy/spec drift or ancestry cannot be reconciled, stop and report. This deliberately conservative bridge is not a general spec revision engine.
- Resume only a proven owned provider thread with exact task/workspace/HEAD context, idle status and confirmed prior turn outcome; no blind start after ambiguous remote outcome. Explicit continuation is a new provider thread in the same execution lineage. Preserve dirty changes and review fingerprint before continuing. A failed or pending candidate must be resolved through explicit host reconciliation; never delete state or reset worktrees automatically.
- Shared Python flock is retained. Initial branch publication, validated push, and draft PR creation/reuse via host Git CLI and gh CLI (GitHub first), never model-side. Auth failure/timeout is distinct from task validation. No force-push, main push, automatic ready/approve/merge. Confirm exact remote branch/PR identity; reject unsupported remote provider explicitly.
- Keep command budgets separate; fix B0/B1 terminal buffered-read issue and add a real PTY regression on supported Unix platforms. Batch-worktree end-to-end fixture mandatory in B2.

## Exit gate

Automated offline fixture with temporary Git repository, local bare remote, fake App Server and fake GitHub CLI covers graph ordering/cycles, cross-batch ancestry, read-only dry-run, workspace reservation/recovery across process restart, explicit resume/continue, input timeout and one submitted PTY line, bounded telemetry and durable reporting, legacy import idempotence/source immutability, explicit historical revalidation, exact reviewed candidate validation, initial publication and non-force validated push, PR reuse, failed push/PR retry without model invocation, and shared exclusion with Python. Use actual batch-worktree strategy in the full flow. Existing-checkout behavior must not be weakened; production hardening stays B4.

Owner gate after B2 merge: run cumulative validation on clean main; install locked Rust binary outside managed repository; explicitly import local legacy state under shared lock; inspect imported provenance and eligible dependency evidence, revalidate owner-selected historical prerequisites as needed; demonstrate dry-run and report with no model; owner runs a disposable real task or explicitly approves a controlled first B3 execution after inspecting parity evidence. Record exact build revision, installed binary, commands, results, unknowns and cutover decision. Do not declare cutover from worker tests alone. If gate fails, retain task.py and stop Rust execution rather than expanding scope. Never run both runners concurrently; legacy fallback must not replay Rust-completed tasks based on stale Python state. No automated live model calls or real remote PR creation in tests.

## Non-goals

B3 structured outcomes, adaptive effort, quotas/budgets, continuous supervision and automated admission policies; B4 Fiscally migration and release; TUI/desktop, other providers, parallelism and distributed execution. No new task for each review fix.
