---
{"id":"B0-0005","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B0-0004"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Runtime review fixes and safety invariants

## Context and objective

Address the owner-approved static review of PR #1 at a5a6835da4ee3cdcb2786382df5504688fa47c64. B0-0001 through B0-0004 have implementation results; do not rewrite their specifications or validation records. The remaining goal is a reliable runtime boundary before owner live smoke and B1. Read AGENTS.md, D1–D12, R1–R7, the B0 protocol audit, pinned schema and owner smoke runbook in the batch worktree. Confirm each finding against current code and version-matched protocol; if a finding is already fixed or not applicable, document evidence instead of introducing speculative changes.

## Scope and implementation stages

1. **CLI outcome correctness.** In src/main.rs, a failed/interrupted/unknown/nonterminal result must not produce exit 0. Only an authoritative matching completed turn with no unresolved critical protocol/policy uncertainty can report success. Distinguish failure, interruption (including Ctrl-C), and unknown outcome with documented nonzero exit codes. Acknowledgement of interrupt alone is not confirmation. Ensure controlled shutdown on error paths, and don't print sensitive raw account/approval payloads unnecessarily. CLI diagnostics must distinguish requested defaults from actually observed effective policy.
2. **Approval policy at the session boundary.** In CodexAdapter::answer_server_request (src/codex.rs), enforce unattended never-accept even if a caller supplies Accept or UserInput. Decline/cancel safely; unknown methods fail closed. Only explicit interactive human decisions may grant supported requests; no implicit approval, session-wide permission amendments or escalation. Correlate requests with owning thread/turn when the schema provides identities; reject mismatch and prevent fabricated/replayed responses where applicable. Keep user input cancellation explicit. A denied action alone need not block an entire task. Wire a minimal interactive CLI handler for owner smoke (explicit opt-in interactive mode, display safe relevant details, accept/decline/cancel, explicit answers for supported questions, bounded wait/no TTY safe cancel). Default live probe remains unattended and network-off. Do not introduce a general permissions framework. Verify actual schema types before mapping requests.
3. **Workspace and session invariants.** Check actual effective cwd, approval policy, sandbox kind, network access and writable roots against explicitly requested workspace policy where exposed by pinned protocol. Reject unexpected extra writable roots, effective cwd mismatch, and missing required controls; account for documented implicit temporary roots and provider-specific normalization without inventing fields or demanding an exact echo unsupported by protocol. Distinguish returned policy from real enforcement; document unobservable restrictions and keep required unverifiable controls fail-closed. Canonicalize paths where appropriate; do not grant Git common-directory access. Prevent resume/start from replacing an already owned thread or active/uncertain turn. A terminal event must contain the matching thread and turn identities and valid terminal status; missing/incorrect IDs, stale or duplicate events and invalid status must not clear current state or report success. Known routine events such as thread/started, turn/started, item/started and item/completed should be recognized rather than classified as unknown critical merely by namespace. Respect verified event ordering and handle delayed events explicitly.
4. **Unknown-outcome lifecycle.** Introduce minimal explicit idle/active/uncertain state (or equivalent), not a general state-machine framework. If a side-effecting start may have executed but the response is lost, malformed or timed out, or an active turn loses authoritative terminal evidence, retain available thread/turn evidence, mark uncertain and refuse another start/resume on the same adapter. No blind retries; recovery/reconciliation proper remains B2. Ensure unexpected terminal events cannot silently unlock this guard. Distinguish definitive server rejection from uncertain transport outcome.
5. **Transport fatal state and bounds.** In src/lib.rs, make fatal failure terminal for all send/request/receive paths, wake pending operations, expose cause to adapter/consumer, stop writer accepting new work, and ensure bounded cleanup/reaping. Check fatal state before enqueue and during wait; handle races rather than assuming a watch notification will arrive after subscription. Event/server-request channel closure cannot masquerade as successful completion or hide queued terminal evidence; report uncertainty when evidence is unavailable. Enforce max outbound frame bytes before writing, as well as existing inbound bound; reject oversized messages explicitly. Retain independent response routing, bounded queues and explicit overload behavior. Preserve no-blind-retry semantics and drain stderr on shutdown.
6. **Remove duplicated controls.** Keep RuntimeControls focused on discovery/diagnostics and CodexAdapter on session-bound steer/interrupt/approval handling. Share narrow request/response encoding and policy logic as needed; migrate existing tests rather than deleting coverage. No broad refactor, new crate, daemon or universal agent abstraction.
7. Update docs/runtime-transport.md and docs/research/B0-owner-smoke.md with actual lifecycle/error semantics, CLI modes and exit codes, effective policy checks, known limitations and precise owner-run smoke instructions. Historical audit remains evidence, not rewritten to claim live success.

## Required regression tests

Use fake App Server and offline fixtures only. Extend current tests to demonstrate:
- CLI completed vs failed/interrupted/unknown/malformed terminal results, Ctrl-C or equivalent shutdown outcome mapping, and safe default invocation without model turns.
- Unattended caller attempting accept or input cannot send permissive response; interactive explicit decisions, missing/timeout/noninteractive input, unsupported requests and request identity mismatch are handled conservatively.
- Effective cwd and writable root mismatch, missing required policy, unexpected thread/turn identity, repeated resume/start on occupied adapter, missing/malformed terminal identity/status, normal lifecycle/item notifications and late/duplicate events.
- Uncertain start cannot be repeated on the same adapter; failure/disconnect while active cannot report completed or unlock new work. Test actual outbound request count, not just error messages.
- Fatal transport refuses new writes, wakes waiters, surfaces failure to event consumers and reaps child on shutdown; outbound oversized frame rejected without writing; pending requests and channel overload remain bounded.
- Retain all previous transport/adapter/control regression coverage (including independent slow-handler response correlation, late responses, stderr draining, fake runner Git tests). Run cumulative scripts/validate.sh. Use deterministic synchronization and bounded waits; no live model/network/credentials.

## Constraints / out of scope

Only review fixes and directly related tests/docs. No task scheduler, SQLite, workspace manager, Git publication changes, new provider, policy DSL, full TUI or B1 work. Do not modify task.py, active specification, or existing verification records. Workers do not stage/commit/push; host runner owns those operations. No nested agent, real Codex model turn or live smoke within this task/CI. Do not loosen sandbox or enable experimental API to make tests pass. Do not assume protocol enforcement from fake fixtures.

## Definition of Done

- All seven review areas addressed or explicitly justified against pinned protocol evidence, with corresponding regression coverage.
- Fatal/unknown states and approval rules enforced in library, not just by CLI conventions.
- CLI can be used for owner smoke with honest exit status and documented safe interactive/unattended behavior.
- Existing and new offline tests, cargo fmt, Clippy, cargo test and scripts/validate.sh pass; git diff --check passes.
- Report actual changed files, commands/results, remaining risks or unverified behavior; leave scoped changes for runner validation/commit/push. Live smoke remains pending owner execution. No claim B0 is accepted until separate owner gate and review.

## Execution report

Record each finding, fix or evidence-based disposition, regression tests, exact validation results and limitations. Do not invent live compatibility evidence.
