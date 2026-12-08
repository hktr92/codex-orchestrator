---
{"id":"B3-0003","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B3-0002"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Resource budgets and rate-limit admission

## Context and scope

Read AGENTS.md, docs/plans/B3-autonomous-execution.md, D1–D12, R1–R7, and relevant B2/source evidence. Implement only this task. Respect the immutable installed B2 host and active policy/spec files during self-hosting.

### Implementation

Use B2 durable usage and rate-limit observations and B3 decision records to implement a deterministic resource admission gate. Support explicit finite owner limits for task count/attempt count and wall-clock scheduling duration, plus optional observed token budgets and quota-window thresholds where observations support them. Record effective policy digest, run/queue identity, counts and deadlines durably; count started attempts even if outcome is unknown. Preserve counters across restart; do not reset limits by replay or relaunch. Separate per-turn observed input/cached/uncached/output/reasoning/total, per-session cumulative values, provider account rate-limit windows, and costs. Do not treat cached tokens as free quota, rate limits as token counts, or estimates as actual bills.

Use latest correlated known usage without double-counting historical replay or resumed threads. For configured token/usage limits, missing/incomplete observations, unknown provider identity, incompatible units or stale required quota evidence must stop further admission with a precise reason. Distinguish no configured limit from unknown observation; retain unknown rather than substituting zero. Persist timestamps and source/provenance of quota snapshots, validate reset/expiry and values, do not mix unrelated accounts/windows. Use advertised non-model limit checks where available; if unsupported report unknown and apply explicit policy. A rate-limit rejection or depleted window is resource stop, never adaptive-effort escalation. No automated purchases, account changes, reset or indefinite sleeping.

Enforce budgets before each new attempt and between turns; use existing bounded turn/command deadlines for in-flight safety. If a single attempt exceeds an observed budget, record overrun and stop future dispatch. Do not claim hard in-flight token cap or cancellation outcome unless provider actually enforces it. Report consumed/remaining/unknown, reason, and next known reset if available. A clock abstraction for deterministic tests; handle restart, wall clock changes and expiry conservatively. Expose read-only budget/decision inspection; no hidden model calls from status/report. Default B2 behavior remains for single explicit run without optional resource policy; continuous mode must require finite bounds.

### Acceptance

Tests for exact limit boundary, overshoot, unknown or incomplete usage, resumed cumulative dedup, stale/missing/invalid quota and reset, exhausted attempts, restart and clock changes, rate-limit denial not escalating, and no provider dispatch when gate denies. Verify no real API or billing operations. Document semantics and limitations, including observed vs hard bounds. Provide reusable gate for B3-0004.

## Definition of Done

Implement behavior and deterministic offline regression tests. Run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Report actual commands/results, changed paths, remaining work and limitations. No nested agent, real provider turn, real GitHub mutation, installation, active task/config/validator changes or live SQLite changes by worker. Do not stage, commit, push or merge. Leave scoped edits for installed B2 host admission, independent validation and publication. Do not implement later tasks early.
