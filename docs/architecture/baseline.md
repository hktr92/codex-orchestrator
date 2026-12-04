# Architecture baseline

Status: D1–D12 approved, detailed runtime contracts pending B0 evidence. See [decisions](../decisions/README.md).

One Rust crate, library and binary, headless-first. Proposed stack: Tokio, Clap, Serde, SQLite, TOML configuration, Markdown specifications, tracing, Git CLI, JSON-RPC over stdio to Codex App Server. Dependency choices are confirmed by B0 research. Do not introduce placeholder modules or abstractions before needed.

Engine owns task registry/DAG, scheduling, policies, workspace, validation, persistent execution and telemetry. Provider adapter owns protocol and runtime capabilities. No separate LLM or general plugin framework.

Project and workspace are distinct: a project has canonical specs and policies; a workspace is a concrete local checkout or batch worktree with stable identity, path, branch/base and Git context. An execution binds to a workspace; sessions are scoped to execution/workspace and never selected globally. The future TUI/desktop may consume the same engine concepts; no UI dependencies now.

Separate task, execution, session, attempt and provider turn. Persist transactionally in repository-scoped SQLite under Git common dir. Reconcile against Git/runtime after interruption; never destroy uncommitted changes. Validation evidence binds exact code, task revision and effective validation policy; integration and acceptance are separate.

Sequential local execution. Runner-owned batch publication to its configured remote branch and one draft PR per batch; no direct main push, automatic merge, force-push or permission elevation. Worker commits remain local. Bounded retries; pause on missing inputs/resources. Distinguish tokens from quota and API-equivalent cost. No paid/reset automation.

One canonical task format derived from EPS. Fiscally migrates rather than retaining prototype task discovery. Archive docs/issues/, preserve IDs/provenance, do not claim historical validation without evidence. Existing checkout and batch worktree supported through generic configuration.

App Server is subprocess stdio. Verify installed protocol, generate version-specific schemas if supported, document experimental capabilities, use fake runtime tests. Real model smoke is owner-run outside implementation worker; no nested Codex.
