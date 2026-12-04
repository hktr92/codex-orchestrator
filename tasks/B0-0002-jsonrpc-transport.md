---
{"id":"B0-0002","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B0-0001"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Async process management and JSON-RPC transport

## Context and objective
Implement the owner-approved B0-0001 client approach and process lifecycle (R1, R2, R5, R6, R7 in docs/decisions/B0-owner-review.md). Read docs/research/codex-app-server.md and docs/decisions/B0-runtime-client.md in the batch worktree. The research record remains historical; the owner review resolves its open decisions. Keep provider-specific transport within Codex adapter boundary; expose a small testable API. Follow verified protocol notes, not generic JSON-RPC assumptions that conflict with Codex.

## Scope and implementation stages
1. Use the selected minimal external client: Tokio process/async I/O, Serde/serde_json and tracing as needed; lock dependencies. Implement subprocess stdio launch with explicit executable/arguments and working directory. Separate stdout protocol framing from stderr diagnostics; bound diagnostic buffers and avoid leaking secrets. Preserve existing scaffold behavior unless intentionally extending CLI.
2. Implement initialize/initialized and the audited newline-delimited protocol without a jsonrpc header, distinct request IDs/correlation, response errors, notifications and inbound server-request dispatch. Use narrowly typed envelopes and serde_json::Value only where payload interpretation is unnecessary; no full schema code generation. Register pending requests before sending. Route notifications and server requests without waiting for unrelated request response. Handle out-of-order replies and unknown messages safely. Bound frame size, queues and outstanding requests. Reader routing must never await approval handling or a slow event consumer in a way that prevents response/server-request progress. Use explicit overload failure and bounded shutdown if critical events cannot be delivered; do not silently drop them. Document overload policy and memory bounds. Reader must continue draining stderr independently via a dedicated task even during shutdown.
3. Provide finite configurable request/start/shutdown deadlines, error propagation on malformed frames, broken pipes, unexpected EOF and process exit. Fail pending requests deterministically; ensure child is reaped on shutdown and startup failure. Avoid orphan tasks and indefinite waits. Define cancellation and late-response behavior; timeout or disconnect after a request may have been sent means remote outcome unknown, not proof it was never executed. No automatic retries of side-effecting requests. Keep request cancellation distinct from remote turn interruption. Transport owns process cleanup; adapter-level turn interruption is added in B0-0004.
4. Build a deterministic fake stdio process (fixture executable or script) and integration tests using no credentials or real agent. Cover handshake, interleaved notifications, out-of-order responses, inbound requests while awaiting reply, protocol errors, timeout, malformed/unknown messages, EOF, stderr and shutdown/reaping. Also cover fragmented/multiple frames, oversized frames, late responses after timeout, concurrent server request while the consumer is deliberately slow, full notification queue/overload, and shutdown while approval remains pending. Prove bounded explicit failure or continued response routing; do not accept deadlock as backpressure. Use bounded waits, no flaky sleep-based synchronization.

## Constraints / out of scope
No actual model turns, real Codex worker spawning, task scheduling, state persistence, retries at task level, provider-specific session/turn semantics beyond initialization, or broad plugin interfaces. Do not link upstream internal Rust crates or introduce SDK/Node/Python bridges. Do not implement generic JSON-RPC framework or new persistence/compatibility framework. Do not modify task.py or active spec. Unknown inbound requests must not be accepted implicitly.

## Acceptance criteria / Definition of Done
- Chosen client communicates bidirectionally with fake process; request/response and event routes are independently testable.
- Pending requests fail and resources terminate on failure/shutdown; no deadlocks for tested interleavings, even when approval/event consumers stall or buffers saturate. Critical-event loss is explicit failure, never success.
- Timeout/EOF/malformed/overload semantics distinguish unknown remote outcome and never cause blind replay. Stderr draining and process reaping demonstrated.
- Deterministic fake-server regression tests exercise specified cases; document any residual protocol limitations.
- cargo fmt/clippy/test and repository validation pass. Clean scoped local commit after success.

## Execution report
Record dependency choices, API shape, tests, commands, results, limitations and commit.
