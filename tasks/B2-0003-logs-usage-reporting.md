---
{"id":"B2-0003","codex":{"model":"gpt-6-luna","effort":"medium"},"depends_on":["B2-0002"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Execution logs, usage accounting and reports

## Context and scope

Read AGENTS.md, docs/plans/B2-runner-parity.md, D1–D12, R1–R7, B1 evidence, and relevant actual code. Build only this task; coordinate with documented later dependencies without implementing later features early.

## Implementation and acceptance criteria

Provide durable bounded per-execution event/command logs with task, execution, attempt, runtime session and provider turn IDs, timestamps, phase/outcome and error context, useful progress on CLI. Reuse state/runtime boundaries; no external telemetry service. Store logs under Git common state directory or SQLite with documented explicit size/retention bounds; do not store secrets, raw auth/account payloads, unbounded model transcripts or environment dumps. Redact sensitive known fields; do not claim perfect secret detection; keep output capture bounded and explicit truncation/unknown markers. Critical state remains durable independently of optional log failures. Preserve preflight and validation durations/status and evidence, distinguish local validation from publication and human acceptance.

Implement per-turn usage snapshots last vs cumulative; deduplicate on stable provider session + turn identity across resume/restart, preserve missing as null, never sum repeated cumulative values, never double-count replayed historical events or migrated legacy rows. Token accounting fields include input, cached subset, uncached when derivable, output, reasoning (subset as provider reports), total, cache hit when denominator known; do not invent values for absent fields. Provider rate-limit observations are timestamped separate metadata, not token balances or spend; supported optional capability shape and missing data safely represented, do not persist auth payloads. No resource budgets or cost estimates in B2.

Provide human-readable execution/session history, machine-readable JSON and CSV reports including legacy provenance once imported, explicit nullable values, status/IDs, wall time and validation time where available. Define aggregation and schema; partial observations must be distinguishable from complete measured totals. Read-only inspection does not create database, files, locks or mutate stale status. Include bounded recent logs by execution/task, no unsafe raw event dump. Document commands and examples.

Acceptance: deterministic fake events with duplicate/out-of-order and historical snapshots, incomplete values, multiple attempts/turns, restart, provider failure, malformed usage, rate-limit event vs quota, log truncation/redaction, JSON/CSV escaping and absent database read-only reports. No model calls, no remote publication, no adaptive scheduling.

## Definition of Done

Implement behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken existing tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Use isolated temporary state and remotes. Report changed files, actual checks/results and limitations. Python host independently validates, commits and publishes its own batch branch. Do not implement B3 or B4.
