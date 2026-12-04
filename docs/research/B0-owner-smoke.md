# B0 owner runtime smoke

Status: pending owner execution. No live model turn was run by the worker or by automated validation.

This gate checks the installed Codex App Server outside the task worker. It is separate from `scripts/validate.sh` and does not count as complete until the owner records actual evidence below. The audited schema reference is CLI 0.173.0; this is not a permanent version pin or live compatibility proof.

## Build and non-model diagnostics

From the reviewed B0 batch worktree, build the binary and inspect the installed runtime:

```sh
cargo build --locked --bin codex-orchestrator
./target/debug/codex-orchestrator agent doctor
./target/debug/codex-orchestrator agent models
./target/debug/codex-orchestrator agent probe
```

These commands do not start a model turn. They read `codex --version`, complete App Server `initialize`/`initialized`, require a valid paginated `model/list` response, and attempt optional `account/read` and `account/rateLimits/read` reads. `doctor` reports the compatibility status, effective policy defaults, experimental API state, and available or unavailable account/rate-limit data. `models` reports IDs and the server-declared supported reasoning efforts. An unknown CLI version is warned about; the successful non-model handshake and required model probe are not proof of turn compatibility or sandbox enforcement.

Required for admission to the live turn: App Server handshake succeeds, model/list has a valid response, the selected model is in the discovered catalog, and the adapter confirms effective workspace-write, approval and network policy on thread start/resume. A required failure blocks the smoke. Account and rate-limit reads and `account/rateLimits/updated` telemetry are optional; unavailable or unknown values remain unavailable. Token usage is separate from subscription quota. Steer, interrupt and request-response methods are schema-supported by the audited protocol, but their live behavior remains unverified until the owner observes it. No experimental API is enabled; experimental user-input requests that arrive unexpectedly are safely cancelled and reported.

## Live new-thread turn

Use a new empty directory outside this repository. Do not point the command at a real project or a directory containing personal data. Network stays disabled unless the owner explicitly adds `--network` for a separately approved need.

```sh
SMOKE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/b0-owner-smoke.XXXXXX")"
./target/debug/codex-orchestrator agent probe --live-turn --workspace "$SMOKE_DIR" --model '<exact-model-id-from-agent-models>'
```

The prompt is fixed and innocuous: “Please respond with the single word: ready”. The command starts a new thread, starts one turn, prints thread and turn IDs, prints observed usage events and terminal status, then exits. The live probe uses workspace-write, approval policy `never`, and network off by default. It never accepts a server request: command/file approvals are declined, user input is cancelled with a blocker report, and unknown methods receive a JSON-RPC method error. A refused action alone does not establish that the overall task could not continue.

## Process restart and same-thread resume

After the first command exits, record its thread ID and run the same binary again against the same disposable workspace. This starts a new turn on that explicit thread; it does not resume a process or repeat the earlier turn.

```sh
./target/debug/codex-orchestrator agent probe --live-turn --workspace "$SMOKE_DIR" --model '<exact-model-id-from-agent-models>' --resume-thread '<recorded-thread-id>'
```

The new process performs a fresh handshake, resumes only the supplied thread ID and prints the new turn ID. Do not substitute another thread ID. Press Ctrl-C to stop an active smoke turn. The CLI asks the adapter to interrupt, waits a bounded interval for the matching terminal event, then closes stdin and reaps the child. It prints whether the interrupt request was acknowledged and the matching terminal status, or `None` when the outcome is unknown. An interrupt acknowledgement is only a cancellation request; `turn/completed` with interrupted status is the confirmation. Missing terminal evidence is unknown, never success.

## Evidence record

Record observed values verbatim. Redact account identifiers and do not include credentials, private prompts, file contents or full environment dumps.

| Field | Observation |
| --- | --- |
| Date/time and operator | Pending |
| Binary build/revision | Pending |
| `codex --version` output | Pending |
| Initialize handshake result and returned userAgent | Pending |
| Compatibility result; required capability results | Pending |
| Selected model ID and supported effort list | Pending |
| New thread ID / first turn ID / terminal status | Pending |
| Actual input, cached-input, output, reasoning and total token usage, including unknown fields | Pending |
| Rate-limit read availability and any update notification observed | Pending |
| Effective sandbox, approval and network policy returned by the server | Pending |
| Approval or user-input request observed and explicit conservative response | Pending |
| Interruption request and matching terminal evidence, if exercised | Pending |
| Process restart and same-thread resume; resumed thread and turn IDs/status | Pending |
| Behavior not exercised; sandbox enforcement evidence or limitation | Pending |
| Overall owner gate | Pending |

Do not claim sandbox enforcement from the returned policy alone. Record any enforcement property that was not directly exercised.

## Cleanup and failure handling

After recording results, remove only the disposable directory created for this smoke:

```sh
rm -rf -- "$SMOKE_DIR"
```

If the turn times out, the process disconnects, a required capability is missing, effective policy differs, or no authoritative terminal event arrives, record the observed status as blocked or unknown. Do not blindly retry a turn whose remote outcome is uncertain. Preserve the thread ID and inspect it through a fresh explicit resume only when the owner decides it is safe. Do not expand sandbox/network permissions to make the gate pass. No model usage, credentials, account changes, reset credits or privileged actions are part of automated validation.
