# Codex App Server protocol audit

Status: verified against the locally installed Codex CLI 0.173.0 on 2026-12-04. No model turn or authenticated App Server session was started. Runtime behavior that has not been exercised is labeled below.

## Sources and reproducibility

- Installed executable: `/usr/bin/codex`; `codex --version` returned `codex-cli 0.173.0`.
- Version-matched public source: OpenAI Codex tag [`rust-v0.173.0`](https://github.com/openai/codex/tree/rust-v0.173.0), dereferenced by `git ls-remote https://github.com/openai/codex.git refs/tags/rust-v0.173.0 refs/tags/rust-v0.173.0^{}` to tag object `1920a2494b8717bb64337a9b49a3fac4af586109` and commit `fcff6f6317b59220fa4a928b10c8f75cc706960d`.
- Official current protocol guide: [Codex App Server](https://developers.openai.com/codex/app-server/). It describes JSON-RPC 2.0 envelopes with the `jsonrpc` field omitted on the wire and newline-delimited JSON over default stdio. It also recommends the Codex SDK for automation/CI; this differs from the already-approved D11 subprocess choice and should be reconsidered by the owner at the B0 review gate. The guide may evolve independently of the pinned local CLI; the generated local schema is the version-specific contract.
- Read-only commands used: `codex --version`, `codex app-server --help`, `codex app-server generate-json-schema --help`, and `codex app-server generate-json-schema --out /tmp/b0-codex-schema`.
- Schema command completed successfully. The committed reproducibility artifact is the aggregate default (non-experimental) schema at [codex_app_server_protocol.schemas.json](schema/codex-cli-0.173.0/codex_app_server_protocol.schemas.json), SHA-256 `b10b8bc4435e24ea060b2b3f5e6126f651f6412f5c94929d3eea742b5b9d1387`. The CLI also generated per-type files and a v2-only aggregate; those redundant files are not retained. The generated JSON is version-specific and was not edited.
- The CLI printed a benign warning that it could not create PATH aliases because the filesystem is read-only. Version and schema generation nevertheless succeeded.

## Bootstrap task.py: current behavior and parity boundary

`task.py` is the imported EPS behavioral baseline, with the local adaptations documented in [bootstrap-runner.md](bootstrap-runner.md). It is not the target architecture. The following are observed behaviors; they are not all endorsed semantics for Rust.

| Area | Current behavior | Parity or correction note |
| --- | --- | --- |
| Task discovery | Reads `tasks/*.md`, parses JSON frontmatter (a YAML subset), validates IDs, model/effort names, argv-array preflight/validation and direct dependency existence. It does not generally detect dependency cycles. | Preserve canonical-task validation and configurable commands; add cycle detection only in its assigned later task. |
| State and exclusion | Creates SQLite in the Git common directory and a nonblocking repository-wide `flock`; any remaining `running` rows become `interrupted` after acquiring the lock. | Preserve repo-wide exclusion and interruption reconciliation. Note that `--dry-run` also creates/opens state and takes the lock, so it is not side-effect-free. |
| Worktrees and Git | Uses a batch branch per task prefix, reuses a matching worktree or creates one from local `main`; checks expected branch/spec bytes. Standard execution requires a clean worktree, satisfied verified dependencies and reachable `origin/main`, unless the publish preflight is skipped. | Retain both checkout and batch-worktree modes in the eventual configurable engine; never push or merge. |
| CLI/error behavior | Supports doctor, report JSON/CSV, next, dry-run, validate-only, effort/model override, PR metadata, resume, continue and sessions. Expected operational exceptions print `task.py: ...` and exit 2; validation command failures return their code. | Preserve the useful CLI surface and clear failure status, but replace implementation-specific reports/state only in their assigned tasks. |
| Runtime policy | Runs `codex -a on-request exec --sandbox workspace-write -c sandbox_workspace_write.network_access=true ... --json`. This explicitly enables workspace-write plus network access and uses on-request approvals. | Do not silently inherit or broaden this policy in App Server. Owner must review explicit defaults before any unattended runtime. |
| Sessions | Persists session/thread id per task/worktree; resume is restricted to that task/worktree and requires the stored id; continue starts a new session using existing files and Git history. | Preserve execution-scoped ownership; no global or cross-workspace resume. App Server thread id is the resumable identity. |
| Event handling | Parses JSONL; records `thread.started`, tracks turns, prints agent messages and command progress, marks `turn.failed` and `error`, and requires a seen thread id and at least one completed turn. Non-JSON lines are omitted. | Replace assumptions about legacy `exec --json` event names with App Server notifications and typed terminal status. Preserve child diagnostics without treating arbitrary stdout as protocol. |
| Usage | Records four integer fields per completed turn: input, cached input, output and reasoning output tokens. Missing/invalid values remain unknown; report sums only when every measured turn has the field. | Preserve unknown-vs-zero and partial-coverage semantics. App Server token notifications expose both last-turn and cumulative usage. Do not equate token counts with quota or money. |
| Validation evidence | Runs configured validation after agent success (or alone in validate-only); records verified `(task, HEAD)` after successful validation and clean worktree. Specification/policy hashes are not part of this bootstrap key. | D12 requires stronger evidence bound to code, task revision and effective validation-policy revision in the Rust design. |

## Wire protocol inventory

The local aggregate schema contains both protocol generations. The methods below are from its v2 request and notification unions unless noted. They establish the advertised contract, not successful runtime behavior.

### Transport, initialization and envelopes

- `codex app-server` defaults to `--listen stdio://`; help labels App Server and schema generation experimental. Official docs specify one JSON-RPC message per newline (JSONL) and omit the JSON-RPC `"2.0"` header on the wire.
- A connection accepts one `initialize` request with required `params.clientInfo` (optional `capabilities`) before any other client request; client then sends `initialized` notification. The response fields in the local schema are `codexHome`, `platformFamily`, `platformOs`, and `userAgent`.
- Request ids are string or integer `RequestId`s. Client requests carry `id`, `method`, optional `params`; success responses echo `id` with `result`; errors echo `id` with `{code,message,data?}`. Notifications have `method` and `params`, no id. Server-initiated requests also carry ids and must be answered with a matching response. Treat response id correlation independently from thread and turn ids.
- There is no `content-length` framing. A transport reader must buffer until newline, handle partial reads and EOF, and a writer must serialize each message as one JSON value followed by newline and flush it.

### Threads, turns and event routing

- New session: `thread/start` accepts policy/context including `cwd`, `model`, `sandbox`, `approvalPolicy`; its response contains `thread` and the effective model/cwd/sandbox/approval data. Resume: `thread/resume` requires `threadId`, with optional compatible overrides and `excludeTurns`; response returns the same thread identity and state. Resume does not start a turn.
- `turn/start` requires `threadId` and `input`; optional fields include `model`, `effort`, `cwd`, `sandboxPolicy`, `approvalPolicy`, `outputSchema`. Its immediate response is distinct from later turn completion.
- Typical ordering established by the official guide: `initialize` response, client `initialized`, `thread/start` response, `turn/start` response, then asynchronous `turn/started`, item/delta/progress notifications and `turn/completed`. The protocol is bidirectional, so approval requests may arrive during this stream. No stronger total ordering between unrelated notifications is assumed.
- Terminal result is `turn/completed` containing `{threadId, turn}`. `turn.status` can be `completed`, `interrupted` or `failed`; failures include structured error. There is no separate `turn/failed` notification in the generated v2 notification union. Legacy `exec --json` `turn.failed` is not the App Server contract.
- `turn/steer` requires `threadId`, `expectedTurnId`, `input`; it appends input to the active turn and does not create another `turn/started`. `turn/interrupt` requires `threadId` and `turnId`; terminal completion is still reported via `turn/completed` with interrupted status. Requests must target the active exact turn.
- Resume contract is thread-based. `thread/read` does not load a thread into the server or emit `thread/started`; `thread/resume` does. Persist thread id only with its owning execution/workspace and handle unavailable/deleted/mismatched threads as explicit errors.

### Capabilities, outputs, models and metering

- Structured output is an optional `outputSchema` on `turn/start`; its behavior and returned item shape are schema-documented but not locally exercised.
- `model/list` accepts optional cursor, limit, modelProvider and includeHidden; response has `data` and optional `nextCursor`. This is the runtime discovery surface. B0-0003 should not assume the EPS sample model `gpt-6-luna` is currently available.
- `thread/tokenUsage/updated` contains `threadId`, `turnId`, and `tokenUsage` with `last` and `total`. Breakdown fields include `inputTokens`, `cachedInputTokens`, `outputTokens`, `reasoningOutputTokens`, `totalTokens`; `cacheWriteInputTokens` defaults to zero in schema. Missing values remain unknown. `account/rateLimits/read` and `account/rateLimits/updated` expose quota/rate-limit snapshots separately from token counts; no quota reset or spend automation belongs in B0.
- Capabilities are negotiated in `initialize.params.capabilities`; `experimentalApi` gates experimental fields/methods. Default generated schema omits experimental protocol surface. Do not set experimental capability merely to use an undocumented feature.

### Approval and user-input requests

- Server requests in the generated schema include `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/tool/requestUserInput`, `mcpServer/elicitation/request`, `item/permissions/requestApproval`, `item/tool/call`, `account/chatgptAuthTokens/refresh`, `attestation/generate`, `applyPatchApproval`, and `execCommandApproval`.
- Approval flow is server request -> client decision response with same id -> optional `serverRequest/resolved` -> final item event. Available command decisions include accept, accept-for-session, decline, cancel, and an execution-policy amendment. File-change decisions include accept, accept-for-session, decline and cancel. User input carries questions and blocking state. Payloads and decision enum are in the pinned schema.
- The bridge must never auto-accept approval, grant permissions not explicitly requested, or elevate sandbox access. For v0 B0, route approval to a host policy/user decision point; if none exists, decline or remain safely blocked. Exact product UX/default policy is an owner review item before unattended execution.

## Stability and evidence status

| Capability | Status | Evidence / limit |
| --- | --- | --- |
| JSONL stdio, initialize/initialized, id-correlated request/response/error and bidirectional request/notification unions | Verified from local CLI help/schema; official guide agrees | No live connection was opened. |
| thread/start, thread/resume, turn/start, steer, interrupt and turn terminal statuses | Verified in local generated schema and official guide | Runtime lifecycle/error ordering must be proven with fake stdio process in B0-0002/0003. |
| approval methods/decision shapes, user input, permission requests | Present in stable default schema | No approval request was observed live; handling policy remains owner review. |
| structured output and model/list | Present in stable schema | No model catalog call or actual structured result was executed. |
| token usage and rate limits | Usage notification and rate-limit methods appear in schema | Actual account/model telemetry and availability are unverified. |
| Experimental API, experimental fields, WebSocket/network transport | CLI/help/docs mark as experimental or unsupported | Excluded from B0 baseline; stdio only. |
| Exact installed binary source build provenance | Not established | Public upstream version tag/commit identified, but installed binary provenance was not inspected. |
| Real model smoke, auth behavior, actual sandbox enforcement and approval UX | Not run by design | Owner-only smoke on disposable workspace is required by B0 plan. |

## Contract examples for B0-0002–0004

These are illustrative wire shapes from the documented protocol and schema, not captured live transcripts. `jsonrpc` is omitted.

```jsonl
{"id":1,"method":"initialize","params":{"clientInfo":{"name":"codex-orchestrator","title":"Codex Orchestrator","version":"0.1.0"}}}
{"id":1,"result":{"codexHome":"/absolute/path","platformFamily":"unix","platformOs":"linux","userAgent":"codex-cli/0.173.0"}}
{"method":"initialized","params":{}}
{"id":2,"method":"thread/start","params":{"cwd":"/isolated/workspace","model":"<discovered-model>","approvalPolicy":"on-request","sandbox":"workspace-write"}}
{"id":2,"result":{"thread":{"id":"thr_example"},"cwd":"/isolated/workspace","model":"<effective-model>","sandbox":"workspace-write","approvalPolicy":"on-request"}}
{"id":3,"method":"turn/start","params":{"threadId":"thr_example","input":[{"type":"text","text":"synthetic fixture prompt"}],"outputSchema":{"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"]}}}
{"id":3,"result":{"turn":{"id":"turn_example","status":"inProgress"}}}
{"method":"turn/started","params":{"threadId":"thr_example","turn":{"id":"turn_example","status":"inProgress","items":[]}}}
{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_example","turnId":"turn_example","tokenUsage":{"last":{"inputTokens":10,"cachedInputTokens":0,"outputTokens":3,"reasoningOutputTokens":0,"totalTokens":13},"total":{"inputTokens":10,"cachedInputTokens":0,"outputTokens":3,"reasoningOutputTokens":0,"totalTokens":13}}}}
{"method":"turn/completed","params":{"threadId":"thr_example","turn":{"id":"turn_example","status":"completed","items":[]}}}
```

Approval requests require the client to answer the server's request id. The fake server should test a request arriving while turn events are in flight, then confirm the decision response and final item/resolution events. It must not simulate an implicit approval.

## Fake stdio test approach

Use a deterministic fixture executable (or small helper binary) whose stdin/stdout are pipes. It reads newline-delimited JSON, validates handshake order, emits fixed responses and notifications, injects a server approval request while a turn is active, and checks the corresponding response id and safe decision. Scenarios should include fragmented reads, multiple messages in one read, out-of-order request responses, malformed/unknown messages, server error envelope, failed/interrupted turns, EOF before completion, stderr draining, graceful close and forced child termination. The fixture uses synthetic ids/events only and cannot reach Codex, credentials or a model. Test persisted session ownership and token fields at the adapter boundary, not in this protocol research task.

## Open owner review

Reconfirm the App Server choice against official guidance recommending the SDK for automation, and approve explicit App Server thread sandbox/approval defaults plus the behavior when approval cannot be surfaced before unattended execution. The inherited runner opts into network access and on-request approvals; that is evidence of current runner behavior, not authorization for the replacement to copy it. No protocol blocker prevents implementing a stdio transport/typed adapter with conservative approval handling. Live model smoke remains a separate human gate.
