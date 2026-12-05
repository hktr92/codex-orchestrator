# Project configuration and task inspection

The repository root contains `orchestrator.toml`, a versioned TOML file. Version 1 accepts only the fields in the root example. Unknown fields and versions fail closed; there are no secret-bearing configuration fields. `tasks_dir` must be a nonempty repository-relative path made only of normal path components. The directory and each discovered task file are canonicalized and must remain inside the project root.

```toml
schema_version = 1
tasks_dir = "tasks"
base_branch = "main"
remote = "origin"

[workspace]
strategy = "batch-worktree" # or existing-checkout
[defaults]
model = "gpt-6-luna"
effort = "medium"
[policy]
network = false
approval_mode = "never" # or on-request
[commands]
preflight = [["cargo", "--version"]]
validation = [["bash", "scripts/validate.sh"]]
[runtime]
startup_timeout_seconds = 10
request_timeout_seconds = 30
shutdown_timeout_seconds = 3
command_timeout_seconds = 900
turn_idle_timeout_seconds = 600
turn_timeout_seconds = 7200
```

Startup, RPC request and shutdown timeouts must be positive and no greater than 300, 3600 and 60 seconds respectively. Command (per argv), turn idle and absolute turn timeouts default to 900, 600 and 7200 seconds when omitted, with a maximum of 86400 seconds and idle <= absolute turn. Validation never inherits the RPC request budget. Each command is an argv array; empty command arrays and empty argv elements are rejected. Project preflight/validation arrays are followed by the corresponding task arrays, preserving order. Task model and effort are the baseline; project defaults are used by later lifecycle policy when task metadata omits a value. Explicit `tasks show --model/--effort` overrides win for inspection. Network and approval are explicit project policy and are not widened by task metadata or CLI inspection overrides. Supported effort labels are `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, `ultra`.

Tasks are only top-level `tasks/*.md` files, with `README.md` excluded. Their existing EPS frontmatter remains a JSON object bounded by `---` lines. The filename stem must equal the `B#-NNNN` metadata ID or begin with that ID followed by a nonempty `-slug`. IDs and dependencies must be unique/known; self-dependencies and duplicate dependency entries fail. Validation must contain at least one command. General cycle detection belongs to B2.

Each task exposes its exact original bytes and a stable lowercase SHA-256 digest of those bytes (no newline normalization or frontmatter rewriting). Discovery and display order is ascending task ID. Effective command composition is project commands first, followed by task commands; each model/effort value resolves from explicit CLI override, task metadata, then project defaults. Omitted task model/effort values use project defaults. Network and approval remain project policy and cannot be widened by task metadata or inspection options.

Read-only CLI commands:

- `cargo run --bin codex-orchestrator -- project show [--root DIR]`
- `cargo run --bin codex-orchestrator -- tasks list [--root DIR]`
- `cargo run --bin codex-orchestrator -- tasks show ID [--root DIR] [--model MODEL] [--effort EFFORT]`

They only read configuration/spec files and print resolved values and revision hashes. They do not create state, workspaces, invoke a model, or execute commands. The existing `agent doctor|models|probe` interface is unchanged.
