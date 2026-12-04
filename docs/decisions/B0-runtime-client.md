# B0 runtime client decision

Status: research decision for B0 implementation; details below are proposed under approved D1, D2 and D11. This does not amend D1–D12. Approval defaults remain an owner review item before unattended execution.

## Choice

Implement the Codex adapter over a supervised `codex app-server` child process using the versioned JSON-RPC/JSONL contract. Do not link the upstream Rust client crates into the orchestrator.

The upstream `codex-app-server-client` at [`rust-v0.173.0`](https://github.com/openai/codex/tree/rust-v0.173.0/codex-rs/app-server-client) is an in-process facade for Codex CLI surfaces: it starts an already initialized runtime and routes typed channels. It removes the process boundary, so it does not implement the approved subprocess ownership/transport boundary. The protocol and app-server crates are Rust workspace path crates, not a separately versioned stable external client API; using them would couple the orchestrator to Codex's internal workspace and runtime dependency graph. Codex upstream is Apache-2.0; the generated protocol contract is sufficient for our small client and avoids copying upstream implementation code.

## Proposed implementation boundary

- `runtime::codex` owns child-process launch and lifecycle, initialize handshake, request ids, method serialization, and mapping wire messages into provider-neutral runtime events.
- A transport type owns the process and four responsibilities: newline-framed stdin/stdout, continuously drained stderr, pending request correlation, and child exit/shutdown. `runtime::codex` owns the event router and approval callback routing. Engine/policy code receives typed session, turn, item, usage, failure, and approval events; it does not parse Codex JSON.
- Use one supervised child per adapter runtime/session owner. Do not add a daemon, remote socket, or process-global session selector. Bind thread id to the creating execution/workspace. Reopen/resume by that recorded thread id only.
- Tokio process and async I/O support the bidirectional stream; Serde and `serde_json` handle wire envelopes and payloads. Keep request ids, thread ids and turn ids as distinct types. `tracing` records lifecycle metadata with payloads and credentials excluded. Add only dependencies needed by the chosen interfaces; there is no need for a general JSON-RPC framework or Codex crate.
- One reader task routes response envelopes to a pending-id map, notifications to an ordered event channel, and server requests to a typed approval/user-input channel; one writer serializes messages and flushes each newline. Bound queues and pending requests. Unknown methods/fields should be handled deliberately: preserve opaque params where forward-compatible routing is safe, but fail closed for unknown server-initiated requests and never auto-approve them.
- Shutdown requests turn interruption when one is active, waits for terminal state for a bounded interval, closes stdin, waits for the child, then terminates/kills only after timeout. Drain stderr until exit. A transport EOF before a terminal turn event is a runtime failure, never success.

## Test and policy boundary

Use a fake stdio child in isolated tests. Prove partial and multiple-line reads, request-id correlation, server requests concurrent with notifications, lifecycle terminal statuses, malformed/error/EOF handling, usage unknowns, bounded queues, and graceful/forced shutdown without starting Codex or a model. Approval tests must demonstrate conservative decline/block behavior and exact response ids.

The inherited runner currently uses `on-request`, `workspace-write`, and explicitly enables network access. The App Server replacement must choose explicit per-thread sandbox and approval settings rather than infer them from Codex user configuration. Until the owner approves unattended defaults and a surfaced approval path, missing approval UX must pause or decline safely; permission escalation is never automatic. This does not prevent B0 transport and adapter implementation with an injectable policy boundary.

## B0-0002–0004 contract

- B0-0002: spawn `codex app-server --listen stdio://`, exchange one JSON object per line, perform `initialize` then `initialized`, multiplex responses and events, own process shutdown.
- B0-0003: use `thread/start` / `thread/resume`, `turn/start`, and `turn/completed`; record actual thread identity, typed events, terminal status, model-list results, and available token usage without treating missing telemetry as zero.
- B0-0004: implement `turn/steer` with exact active turn id, `turn/interrupt`, and bidirectional approval/user-input requests behind a conservative policy interface. Structured output (`outputSchema`) is supported by schema but should remain optional and be tested only with fake fixtures unless a live owner smoke explicitly includes it.

Evidence, version-specific schema, task.py parity notes, and remaining verification limits are in [codex-app-server.md](../research/codex-app-server.md).
