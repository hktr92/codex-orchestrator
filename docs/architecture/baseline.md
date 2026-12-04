# Architecture baseline

Status: direction approved, contracts pending protocol spike and runner audit.

Start with a single Rust crate exposing a library and binary. Headless-first. Proposed stack: Tokio, Clap, Serde, SQLite, TOML configuration, Markdown specifications, tracing, Git CLI, JSON-RPC over stdio to Codex App Server. No dependencies are selected or installed by this bootstrap.

Logical responsibilities: task registry and DAG, scheduler, policy, execution/session lifecycle, workspace, validation, persistence and telemetry. Define concrete modules as tasks require them; no empty abstraction layers.

The engine owns task state, policies, evidence and resource decisions. An agent adapter owns runtime-specific protocol and capabilities. Codex is first; refine a vendor-neutral contract with evidence from a second runtime instead of anticipating every provider.

Separate task, execution, session, attempt and provider turn. Persist state and reconcile against Git and the runtime after interruption. A completed agent turn does not prove a task is complete. Validation is independent and tied to the exact code/specification revision. Human acceptance and integration are separate.

Sequential worktree execution first; no automatic push/merge. Treat approvals as explicit; never silently elevate permissions or consume paid/reset resources. Distinguish model token telemetry, API-equivalent estimates and actual subscription usage. Bound retries, detect no-progress and stop on environmental blockers.

App Server protocol availability and event semantics must be verified against an installed version before implementation. Generate version-specific schemas and test against a fake runtime as part of the future spike.
