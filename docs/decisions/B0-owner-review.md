# B0 owner review — approved R1–R7

Status: approved by owner on 2026-12-04 following B0-0001 review (PR #1). Applies to remaining B0 tasks and subsequent batches. D1–D12 remain in force as refined below; these decisions resolve the open owner-review items in the historical research documents. B0-0001 and its validation evidence are not rewritten.

Evidence: B0-0001 owner-reported commit 81a4fda, CLI 0.173.0, generated default aggregate schema and research at PR #1 head 4fd470cf6e0b3142bc4e7e7e5fed9a203c9586f2. Schema verification is not a live runtime test. See docs/research/codex-app-server.md and docs/decisions/B0-runtime-client.md in the B0 batch.

## R1 — Keep Codex App Server

D11 remains approved. App Server is the integration surface for session lifecycle, turn steering/interruption, approvals, streaming and later TUI/desktop. No SDK bridge or codex exec in the target Rust adapter. SDK guidance for automation was considered; this product needs direct runtime interaction.

## R2 — Own minimal Rust client

Use Tokio, Serde/serde_json and tracing as needed, with supervised stdio child and small typed provider-specific wire contracts. No upstream internal Rust crates, additional language runtime, universal JSON-RPC framework or generated entire protocol. Respect audited initialize/initialized and JSONL framing. Keep provider details out of engine.

## R3 — Explicit runtime policy

| Setting | Interactive (default) | Unattended |
| --- | --- | --- |
| Sandbox | workspace-write | workspace-write |
| Network access | off unless explicitly enabled | off unless explicitly enabled |
| Approval policy | on-request | never |
| Approval requests | explicit human accept/decline/cancel; safe deny/cancel when no handler | never auto-accept; safe deny/cancel |
| User input | explicit human response or cancellation | report blocked if input required |
| Permission escalation | only explicit human approval within supported policy | prohibited |

Network opt-in is project-specific (e.g. Fiscally may need local services and dependency downloads); do not inherit user configuration silently. Explicit thread/start, resume and turn policy mapping must use the installed protocol's actual shapes. Check effective policy where observable; fail closed on known mismatch or inability to enforce a required control. Do not treat schema as proof of actual sandbox enforcement. Unknown requests fail closed; denied action need not block entire task if permissible alternative exists. No generic permission framework. TOML field names remain B1 design, not frozen here.

## R4 — Host-owned Git operations (refines D8/D12)

Owner amendment after B0-0002: Python bootstrap now also owns scoped staging/commit and push. It validates the candidate and then the committed result before recording/publishing; existing dirty changes require explicit --commit-existing authorization. Initial branch publication and draft PR creation remain manual. In Rust, agent edits workspace and runs development checks; host runner owns scoped staging/commit, independent validation, push and draft PR creation/reuse. Do not grant agent extra Git common-directory permissions just to commit. Start from known clean workspace; preserve unrelated/user edits and reject ambiguous commit scope. Validate candidate, commit only intended changes, verify exact committed state and run required independent gate on that state before recording/publishing validation. Failed validation or publishing remains explicit; no automatic main push, force-push, approval or merge. Human review and integration preserve ancestry. B1-0005 owns host commit and evidence; B2-0004 owns publication before cutover. No Git implementation in B0.

## R5 — Version-aware protocol

Initial audited schema is CLI 0.173.0, not a permanent version pin. Discover installed version and capabilities. Known tested compatible version: normal execution. Unknown version: warn and run non-model compatibility probe (handshake and required capability checks). Required incompatibility or unconfirmed required control: refuse execution. Optional unavailable capability: disable dependent feature and report reason. No automatic enabling of experimental API. Use narrow typed shapes plus opaque additive fields; do not generate all Rust types from the schema. Handshake is not proof of all runtime behavior; real owner smoke remains required. Do not claim a version tested live before evidence.

## R6 — Transport safety invariants

- Response correlation must remain independent of slow event consumers or approval handlers. Reader cannot await user decision or block indefinitely on full event queues. Bounded queue/frame/request resources; if critical event delivery cannot continue, fail explicitly and shut down safely rather than silently lose events or deadlock.
- Request timeout or disconnect after send can mean unknown remote outcome; do not automatically replay side-effecting requests (especially turn/start). Transport cancellation is distinct from confirmed remote interruption. Reconciliation comes in B2.
- EOF before authoritative terminal event is not success. Drain stderr continuously, including shutdown; bound diagnostics, redact secrets and reap child. Adapter shutdown may request interrupt with bounded wait before transport cleanup.
- Test adverse interleavings and overload with fake stdio process, including late replies, stalled handlers, full queues, unknown outcomes and shutdown races.

## R7 — Owner-only live smoke

All automated tests use fake process/fixtures. No nested agent, real model turn or usage-consuming validation inside workers or CI. At B0 exit, owner explicitly runs the documented smoke on disposable workspace outside worker, verifies actual version, model, session creation, turn events, policy, usage/capabilities, restart/resume and relevant controls. Record actual observed evidence and untested behavior. No claim of live compatibility or enforcement without evidence. If gate fails or is unexecuted, do not accept B0 or authorize B1. Read-only version/help/schema commands remain allowed for research.
