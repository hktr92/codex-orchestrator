---
{"id":"B0-0003","codex":{"model":"gpt-6-luna","effort":"medium"},"depends_on":["B0-0002"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Codex adapter: sessions, turns, streaming and usage

## Context and objective
Use B0-0002 transport, B0-0001 protocol evidence and approved R1–R7 (docs/decisions/B0-owner-review.md) to implement a minimal runtime adapter. Keep provider identifiers and wire structs in Codex boundary; no universal capability framework.

## Scope and implementation stages
1. Define minimal typed runtime-facing session/turn identifiers, state and errors as required by the actual methods. Implement thread start, resume and read where supported; require explicit thread identity, verify returned identity, never use global last or silently create replacement thread.
2. Implement turn start with explicit prompt, working directory/sandbox/model/effort where protocol supports them. Introduce a small typed runtime policy input consumed by thread/start, resume and turn/start: workspace-write, network disabled unless explicit project opt-in, interactive on-request, unattended never. Use version-specific schema shapes; do not inherit permissive user defaults or silently widen policy. Verify effective policy where reported, reject known conflicts/unsupported required controls before executing a turn. If effective enforcement is not observable, record the limitation for B0-0004 owner gate. No Git common-directory write grant merely for commits. The adapter does not read project TOML yet. Correlate lifecycle notifications with thread/turn, tolerate verified event ordering and reject mismatches. Turn completion, failure, interruption and unknown outcome remain distinct; transport success is not task success. Treat turn/completed status as authoritative, not legacy turn.failed. An uncertain turn/start is not automatically repeated; retain thread/turn evidence for later reconciliation. Support optional outputSchema as a narrow pass-through if needed by verified protocol; structured outcome policy remains B3.
3. Surface streaming messages, command progress, errors and relevant metadata through typed events; preserve enough raw information for diagnosis without logging secrets by default. Accept unknown additive events safely; unknown critical events produce explicit uncertainty. Do not emit unbounded raw transcripts.
4. Surface provider-reported token usage fields with their scope (turn/thread/cumulative as documented); preserve missing vs zero, cached/total and reasoning subsets. Do not sum repeated cumulative events or infer subscription quota. B2 owns persistent accounting; document normalization and resume implications.
5. Add fake-server scenarios for new thread, same-thread resume after restart, read, streaming, completion, failure, mismatched IDs, disconnect and usage events including duplicates/missing fields. Cover explicit policy serialization (both modes, network opt-in, resume and turn overrides), refusal of known incompatible effective policy, unknown outcomes and no blind retry. Model/effort catalog discovery and UI are B0-0004.

## Constraints / out of scope
No live model turn, nested agent, task orchestration, SQLite, adaptive policies, generic scheduler, cross-provider implementation or automatic retry of uncertain turn/start. Until B0-0004 implements approvals, unsupported inbound requests must fail closed or terminate safely; never implicitly authorize.

## Acceptance criteria / Definition of Done
- Session identity explicit and scoped; resume does not silently fork or create a session.
- Turn lifecycle and event mapping exercised with fake server, including failure, disconnect and uncertain starts without automatic replay.
- Explicit policy mapping follows R3; missing/unsupported required controls fail closed. No implicit network enablement or sandbox escalation.
- Usage semantics documented and tests demonstrate no fabricated or double-counted totals at this layer.
- Existing transport tests and cumulative repository validation pass. Clean scoped local commit after success.

## Execution report
Record implemented methods, unsupported capabilities, event/usage semantics, actual tests and commit.
