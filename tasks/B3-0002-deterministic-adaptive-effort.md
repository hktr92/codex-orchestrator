---
{"id":"B3-0002","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B3-0001"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Deterministic policies and adaptive reasoning effort

## Context and scope

Read AGENTS.md, docs/plans/B3-autonomous-execution.md, D1–D12, R1–R7, and relevant B2/source evidence. Implement only this task. Respect the immutable installed B2 host and active policy/spec files during self-hosting.

### Implementation

Build a pure typed deterministic decision function over the B3-0001 host outcome, exact prior attempt, provider capabilities, validation outcome, reviewed candidate state and explicit versioned owner policy. Keep default single attempt at selected task/CLI effort; opt-in adaptive execution with finite max attempts, finite ordered allowed efforts, start effort and ceiling. Example policy medium -> high -> xhigh only if each advertised and owner permitted; do not assume naming/order for every provider or silently select unadvertised values. Keep model unchanged; no extra classification agent. Reject malformed, conflicting or unbounded policy.

Define documented recoverable classes, such as a known terminal attempt with structured incomplete implementation or a reproducible candidate validation failure and an owner-reviewed continuation. A terminal success without validated candidate is not another reasoning attempt. Unknown/disconnected, active thread, malformed/unsupported report, required input, approval/policy denial, resource stop, changed spec/policy/head or publication failure must not trigger effort escalation. If same-thread resume or new-session continuation is permitted, use B2 recovery checks (exact owned history, terminal/idle, reviewed candidate fingerprint, no unknown replay). Default to stopping for explicit owner candidate resolution; any future pre-authorized policy hook must enforce the same host scope and identity checks. No destructive reset or blind replay.

Persist each decision and reason, effective model/effort, policy digest, ordinal, limits, previous attempt identity and chosen continuation mode transactionally before model-side action. Enforce max attempts across process restart and CLI invocation; distinguish attempt from turn/session, retain complete lineage, preserve older usage/evidence. Recheck capability, state and exact candidate before dispatch. Include read-only explanation of proposed decision and limit state, plus explicit opt-in CLI/config parsing compatible with old configs. Do not change active orchestrator.toml or validator. Integrate with resource admission boundary for B3-0003; no continuous queue here.

### Acceptance

Table-driven tests for allowed bounded escalation, exhaustion, unsupported levels, non-escalatable failure classes, unknown outcomes, changed candidate, stale revision, no-change and publication errors; fake runtime integration demonstrates correct requested effort and bounded attempts, no model call on denial, persisted retry counters/decisions after restart. Defaults preserve B2 single-task behavior. Document policy examples as non-active examples; no live provider calls.

## Definition of Done

Implement behavior and deterministic offline regression tests. Run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Report actual commands/results, changed paths, remaining work and limitations. No nested agent, real provider turn, real GitHub mutation, installation, active task/config/validator changes or live SQLite changes by worker. Do not stage, commit, push or merge. Leave scoped edits for installed B2 host admission, independent validation and publication. Do not implement later tasks early.
