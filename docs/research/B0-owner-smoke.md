# B0 owner runtime smoke

Status: owner-reported new-thread and same-thread resume smoke PASSED on 2026-12-04. Automated validation of the final clean main revision is an independent gate. No live model turn was run by a worker or automated validation.

This gate checks the installed Codex App Server outside the task worker. It is separate from `scripts/validate.sh` and does not count as complete until the owner records actual evidence below. The audited schema reference is CLI 0.173.0; this is not a permanent version pin or live compatibility proof.

## Build and non-model diagnostics

From the reviewed B0 batch worktree, build the binary and inspect the installed runtime:

```sh
cargo build --locked --bin codex-orchestrator
./target/debug/codex-orchestrator agent doctor
./target/debug/codex-orchestrator agent models
./target/debug/codex-orchestrator agent probe
```

These commands do not start a model turn. They read `codex --version`, complete App Server `initialize`/`initialized`, require a valid paginated `model/list` response, and attempt optional `account/read` and `account/rateLimits/read` reads. `doctor` reports compatibility, requested policy defaults (clearly labeled as not observed), experimental API state, and account/rate-limit availability without printing those payloads. `models` reports IDs and the server-declared supported reasoning efforts. An unknown CLI version is warned about; the successful non-model handshake and required model probe are not proof of turn compatibility or sandbox enforcement.

Required for admission to the live turn: App Server handshake succeeds, model/list has a valid response, the selected model is in the discovered catalog, and the adapter confirms effective workspace-write, approval and network policy on thread start/resume. A required failure blocks the smoke. Account and rate-limit reads and `account/rateLimits/updated` telemetry are optional; unavailable or unknown values remain unavailable. Token usage is separate from subscription quota. Steer, interrupt and request-response methods are schema-supported by the audited protocol, but their live behavior remains unverified until the owner observes it. No experimental API is enabled; experimental user-input requests that arrive unexpectedly are safely cancelled and reported.

## Live new-thread turn

Use a new empty directory outside this repository. Do not point the command at a real project or a directory containing personal data. Network stays disabled unless the owner explicitly adds `--network` for a separately approved need.

```sh
SMOKE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/b0-owner-smoke.XXXXXX")"
./target/debug/codex-orchestrator agent probe --live-turn --workspace "$SMOKE_DIR" --model '<exact-model-id-from-agent-models>'
```

The prompt is fixed and innocuous: “Please respond with the single word: ready”. The command starts a new thread, starts one turn, prints thread and turn IDs, prints observed usage events and terminal status, then exits. The live probe uses workspace-write, approval policy `never`, and network off by default. It never accepts a server request: command/file approvals are declined, user input is cancelled with a blocker report, and unknown methods receive a JSON-RPC method error. A refused action alone does not establish that the overall task could not continue.

For an explicitly interactive smoke, add `--interactive` in a real terminal. The policy changes to `on-request`; the CLI displays safe request details and asks for an explicit accept, decline, or cancel. It asks for explicit values for supported user-input questions. A missing TTY, timeout, malformed question set, or unsupported request is cancelled safely. No session-wide amendments or escalation are supported. The unattended invocation above remains the default. Network remains disabled unless `--network` is explicitly added.

```sh
./target/debug/codex-orchestrator agent probe --live-turn --workspace "$SMOKE_DIR" --model '<exact-model-id-from-agent-models>' --interactive
```

Exit codes are `0` only for matching `turn/completed` status `completed` with no unresolved critical event, `2` for operational error or failed turn, `3` for an interrupted turn confirmed by matching terminal evidence, `4` for unknown or malformed outcome, and `5` for completed turns with cancelled required user input. Ctrl-C sends an interrupt request and performs bounded shutdown. The request acknowledgement alone is not interruption confirmation; absent matching terminal evidence exits `4`.

## Process restart and same-thread resume

After the first command exits successfully, record its thread ID and run the same binary again against the same disposable workspace. This starts a new turn on that explicit thread; it does not resume a process or repeat the earlier turn. Do not retry a command that exited `4`; its remote outcome is unknown. Preserve the thread ID and let the owner decide whether to inspect or explicitly resume it.

```sh
./target/debug/codex-orchestrator agent probe --live-turn --workspace "$SMOKE_DIR" --model '<exact-model-id-from-agent-models>' --resume-thread '<recorded-thread-id>'
```

The new process performs a fresh handshake, resumes only the supplied thread ID, checks the server-returned effective approval, sandbox/network, cwd, and writable roots, then prints the new turn ID. Unexpected or unobservable required policy blocks the turn. The resumed thread must be confirmed idle; active or uncertain threads are rejected pending explicit reconciliation. Do not substitute another thread ID. Press Ctrl-C to stop an active smoke turn. The CLI asks the adapter to interrupt, waits a bounded interval for the matching terminal event, then closes stdin and reaps the child. It reports whether the interrupt request was acknowledged and matching terminal status. An interrupt acknowledgement is only a cancellation request; `turn/completed` with interrupted status is the confirmation. Missing terminal evidence is unknown, never success.

## Evidence record

Record observed values verbatim. Redact account identifiers and do not include credentials, private prompts, file contents or full environment dumps.

| Field | Observation |
| --- | --- |
| Date/time and operator | 2026-12-04, owner; exact timestamps not recorded |
| Binary build/revision | cc2c0115f5f9131c2eaa726d4900300c14e9829f plus local rustfmt changes (owner terminal showed four modified files); matching reported formatting applied in 531703f. Exact clean revision validation pending. |
| `codex --version` output | 0.173.0 reported by compatibility probe |
| Initialize handshake result and returned userAgent | Succeeded as prerequisite of both live probes; literal userAgent not captured |
| Compatibility result; required capability results | Both compatible; model/list admission succeeded |
| Selected model ID and supported effort list | gpt-6-luna; effort catalog not captured |
| New thread ID / first turn ID / terminal status | 01a2412d-4aaf-7883-9489-d39475385bd8 / 01a2412d-4ac5-72c1-9607-cfc99817988c / Completed, exit 0 |
| Actual input, cached-input, output, reasoning and total token usage, including unknown fields | First last: 20572 / 11520 / 5 / 0 / 20577. Resume last: 24367 / 20352 / 5 / 0 / 24372. Resume total: 44939 / 31872 / 10 / 0 / 44949. |
| Rate-limit read availability and any update notification observed | Update notification observed on both turns; read availability not captured |
| Effective sandbox, approval and network policy returned by the server | workspaceWrite, never, networkAccess=false, excludeSlashTmp=false, excludeTmpdirEnvVar=false on both turns |
| Effective cwd and writable roots returned by the server | Adapter admission verified cwd; literal effective cwd not printed; writableRoots=[] (cwd implicit) |
| Approval or user-input request observed and explicit conservative response | Not exercised live; fake tests cover policy paths |
| Interruption request and matching terminal evidence, if exercised | Not exercised live |
| Process restart and same-thread resume; resumed thread and turn IDs/status | Same thread 01a2412d-4aaf-7883-9489-d39475385bd8 / new turn 01a2412d-c9d1-7803-af2b-658421f40a00 / Completed, exit 0. Historical thread/tokenUsage/updated correlated to first turn. |
| Behavior not exercised; sandbox enforcement evidence or limitation | No live steer, interruption, approval, blocked write/network, or optional-method failure exercise. Returned policy is not proof of OS enforcement. Fake tests are not live evidence. |
| Overall owner gate | Live new-thread/resume smoke PASS; owner authorizes proceeding to B1 after formatting. Clean-main automated validation still required before running B1. |

Do not claim sandbox enforcement from the returned policy alone. Record any enforcement property that was not directly exercised.

## Cleanup and failure handling

After recording results, remove only the disposable directory created for this smoke:

```sh
rm -rf -- "$SMOKE_DIR"
```

If the turn times out, the process disconnects, a required capability is missing, effective policy differs, or no authoritative terminal event arrives, record the observed status as blocked or unknown. Do not blindly retry a turn whose remote outcome is uncertain. Preserve the thread ID and inspect it through a fresh explicit resume only when the owner decides it is safe. Do not expand sandbox/network permissions to make the gate pass. No model usage, credentials, account changes, reset credits or privileged actions are part of automated validation.

## Live resume regression observation

Owner-reported CLI 0.173.0 new-thread probe: completed, exit 0; reported workspaceWrite, approval never, network false, token usage 20,572 input / 11,520 cached input / 5 output / 0 reasoning, and a rate-limit update. Subsequent resume returned the same thread and a new turn but failed with IdentityMismatch for the previous turn ID (exit 4); the method and final status are unconfirmed. The follow-up patch separates known historical notifications from active-turn events. Repeat the smoke pair on a fresh disposable thread after local validation. Do not blindly retry the uncertain turn; leave its original thread for explicit inspection/reconciliation. B0 owner gate remains pending successful resume.

Owner-reported follow-up smoke: new thread exit 0; resume returned the same thread, a new turn ID, historical thread/tokenUsage/updated was identified, current-turn usage and rate-limit update arrived, and terminal status was Completed. Resume exited 4 because thread/goal/cleared was classified as critical. The observed cumulative input/cached/output/total tokens were 44923/31872/10/44933 (sum of both last snapshots). The goal notification is handled as owned-thread metadata in the follow-up patch. Final successful resume exit status and exact clean build revision remain pending; the reported git pull failed due to unstaged changes. No claim of full gate acceptance.

## Final successful smoke pair

Both fresh-thread and resumed probes exited 0 after PRs #2 and #3. Prior failed attempts remain historical observations; do not treat them as the final gate result. The owner authorized moving to B1 after publishing formatting. No additional live calls are needed for the same basic smoke; other live behavior remains unverified as recorded above.
