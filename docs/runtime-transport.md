# Codex transport (B0-0002)

`codex_orchestrator::Transport` owns one configured child process. `TransportConfig` supplies the executable, arguments, working directory, start/request/shutdown deadlines, and limits. `connect` starts the process, sends `initialize`, and sends `initialized`; callers then use `request`, `notify`, `events`, `server_requests`, and `respond_server_request`. The wire contract uses one JSON object per line and omits the `jsonrpc` field.

The stdout reader routes correlated responses to their waiter and uses nonblocking bounded delivery for notifications and server requests. A full event or server-request queue is a transport failure; the reader never waits for a consumer. The writer queue, pending request map, event queue, server-request queue, and individual frame are bounded by configuration. A timeout or disconnect after a request may have been written reports `outcome_unknown`; timed-out and cancelled local waiters are removed, late replies are ignored, and no request is retried. Unknown server requests are exposed to the caller but are never answered automatically. The caller must explicitly respond or leave the request unresolved.

stderr is drained by its own task throughout process lifetime and shutdown. Its contents are discarded to avoid retaining or printing secrets; only a byte count is exposed for diagnostics. Shutdown closes stdin, waits for the configured deadline, kills and reaps a child that does not exit, then joins transport tasks with bounded waits. Dropping the transport uses Tokio's `kill_on_drop` as a final child-process guard; explicit `shutdown` is the supported cleanup path.

The fake process tests cover handshake, out-of-order correlations, interleaved event and server-request routing, protocol errors, malformed and unknown frames, frame and queue overload, late responses, EOF, stderr draining, and shutdown with an unresolved approval request. These tests do not establish live Codex compatibility, runtime policy enforcement, or actual approval behavior; those remain owner-smoke evidence under R7.

## B0-0002 implementation report

- Dependencies: Tokio 1.54.1 for process/async I/O, tasks, channels and deadlines; Serde 1.0.229 and serde_json 1.0.154 for narrow envelopes and opaque payloads. Versions are locked in `Cargo.lock`. Tracing was not added because the transport does not emit payload or process diagnostics; stderr contents are deliberately discarded.
- Checks: `bash scripts/validate.sh` passed, including `cargo fmt --all -- --check`, locked clippy, and locked tests. The agent-lsp diagnostics, build and test checks also passed.
- Limits: protocol behavior is proven only against the synthetic fake process. No live CLI handshake or model turn ran. Connection failure and cancellation do not prove a remote operation was not executed. The event API uses one receiver per transport; consumers that stop draining it cause explicit overload failure by design.
