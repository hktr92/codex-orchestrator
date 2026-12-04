# Architecture baseline

Status: D1–D12 and R1–R7 approved. See [decisions](../decisions/README.md) and [B0 owner review](../decisions/B0-owner-review.md). B0-0001 schema audit is complete; runtime behavior remains subject to fake-process tests and owner smoke.

One Rust crate, library and binary, headless-first. Proposed stack: Tokio, Clap, Serde, SQLite, TOML configuration, Markdown specifications, tracing, Git CLI, JSON-RPC over stdio to Codex App Server. B0 runtime uses Tokio, Serde/serde_json and tracing; later dependencies are selected by their own tasks. Do not introduce placeholder modules or abstractions before needed.

Engine owns task registry/DAG, scheduling, policies, workspace, validation, persistent execution and telemetry. Provider adapter owns protocol and runtime capabilities. No separate LLM or general plugin framework.

Project and workspace are distinct: a project has canonical specs and policies; a workspace is a concrete local checkout or batch worktree with stable identity, path, branch/base and Git context. An execution binds to a workspace; sessions are scoped to execution/workspace and never selected globally. The future TUI/desktop may consume the same engine concepts; no UI dependencies now.

Separate task, execution, session, attempt and provider turn. Persist transactionally in repository-scoped SQLite under Git common dir. Reconcile against Git/runtime after interruption; never destroy uncommitted changes. Validation evidence binds exact code, task revision and effective validation policy; integration and acceptance are separate.

Sequential local execution. Runner-owned batch publication to its configured remote branch and one draft PR per batch; no direct main push, automatic merge, force-push or permission elevation. Both Python bootstrap and Rust host runners own scoped staging and commits, with independent validation bound to the exact resulting commit. Python pushes validated commits; draft PR creation remains manual until Rust publication. Agent write access need not include Git common metadata. Bounded retries; pause on missing inputs/resources. Distinguish tokens from quota and API-equivalent cost. No paid/reset automation.

One canonical task format derived from EPS. Fiscally migrates rather than retaining prototype task discovery. Archive docs/issues/, preserve IDs/provenance, do not claim historical validation without evidence. Existing checkout and batch worktree supported through generic configuration.

App Server is supervised subprocess stdio, newline-delimited JSON-RPC without a jsonrpc field on the wire. Use a minimal external Rust client (no SDK bridge or upstream internal crates); keep provider wire types local to the adapter. One reader routes responses, events and inbound requests independently; bounded queue saturation must fail explicitly rather than block response routing or silently lose critical events. Bound request, frame and shutdown resources. Timeout/disconnect may leave remote outcome unknown; never blindly repeat a side-effecting request.

Default workspace-write, network off, interactive on-request or unattended never; explicit policy and safe cancellation/denial when approval cannot be surfaced. Network opt-in is project-specific. Verify compatibility against the installed version and discovered capabilities; unknown versions require warning and a non-model compatibility probe, incompatible required protocol prevents execution. Do not enable experimental API by default. Real model smoke is owner-run outside implementation worker; no nested Codex.
