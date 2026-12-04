---
{"id":"B0-0002","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B0-0001"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Async process management and JSON-RPC transport

## Context and objective
Implement the selected B0-0001 client approach and process lifecycle. Keep provider-specific transport within Codex adapter boundary; expose a small testable API. Follow verified protocol notes, not generic JSON-RPC assumptions that conflict with Codex.

## Scope and implementation stages
1. Add only necessary dependencies, lock them, and implement subprocess stdio launch with explicit executable/arguments and working directory. Separate stdout protocol framing from stderr diagnostics; bound diagnostic buffers and avoid leaking secrets. Preserve existing scaffold behavior unless intentionally extending CLI.
2. Implement or reuse handshake and versioned framing, request IDs/correlation, response errors, notifications and inbound server-request dispatch. Register pending requests before sending. Route notifications and server requests without waiting for unrelated request response. Handle out-of-order replies and unknown messages safely. Support bounded buffering/backpressure and explicit errors rather than silent loss of critical events.
3. Provide finite configurable request/start/shutdown deadlines, error propagation on malformed frames, broken pipes, unexpected EOF and process exit. Fail pending requests deterministically; ensure child is reaped on shutdown and startup failure. Avoid orphan tasks and indefinite waits. Define cancellation behavior; do not equate transport cancellation with remote turn cancellation.
4. Build a deterministic fake stdio process (fixture executable or script) and integration tests using no credentials or real agent. Cover handshake, interleaved notifications, out-of-order responses, inbound requests while awaiting reply, protocol errors, timeout, malformed/unknown messages, EOF, stderr and shutdown/reaping. Use bounded waits, no flaky sleep-based synchronization.

## Constraints / out of scope
No actual model turns, real Codex worker spawning, task scheduling, state persistence, retries at task level, provider-specific session/turn semantics beyond initialization, or broad plugin interfaces. Reuse verified upstream client if chosen; do not duplicate its working features. Do not modify task.py or active spec. Unknown inbound requests must not be accepted implicitly.

## Acceptance criteria / Definition of Done
- Chosen client communicates bidirectionally with fake process; request/response and event routes are independently testable.
- Pending requests fail and resources terminate on failure/shutdown; no deadlocks for tested interleavings.
- Deterministic fake-server regression tests exercise specified cases; document any residual protocol limitations.
- cargo fmt/clippy/test and repository validation pass. Clean scoped local commit after success.

## Execution report
Record dependency choices, API shape, tests, commands, results, limitations and commit.
