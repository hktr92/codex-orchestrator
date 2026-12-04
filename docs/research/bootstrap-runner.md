# Bootstrap runner provenance and compatibility

The original runner was imported unchanged in commit 8e64b63452fb57edd0b3e549e66d86d24352293b from the private EPS Ticketing repository:
- Source commit: c29e2dff2ef72007830fda7b0f4c979a69ab1b7e
- Source path: task.py
- Source blob: 74f6e19d65a8782ee4fe9791d6b6763587125d57

The working copy changes only the project description, worker preamble, local state directory name and doctor probes (Rust tooling instead of Docker/Node/pnpm). Existing CLI, worktree rules, session handling, SQLite schema, token capture and validation behavior are retained.

The runner requires POSIX file locking, local main, and a reachable origin/main for regular agent execution unless explicitly skipped. State lives under the Git common directory in orchestrator-task-state/. Do not commit local state or credentials.

The parser accepts JSON frontmatter (a YAML subset), not arbitrary YAML. Task ID prefix selects batch branch. Same-prefix dependencies require a verified ancestor; cross-prefix dependencies additionally require integration into main/origin/main. Human merges preserving ancestry. Resume is restricted to the same task/worktree; continue starts a new session using existing files and Git history.

Known inherited limitations to investigate in planning: no general cycle detection, dry-run opens local state and can reconcile interrupted run rows, verified records are keyed to task and commit rather than specification hash, session telemetry depends on CLI JSONL semantics, and model/effort names are not discovered dynamically. Existing approval/sandbox/network defaults must be reviewed before unattended execution. Do not mistake this compatibility bridge for the target Rust architecture.

Bootstrap validation is local; no real Codex calls were made when preparing this scaffold.
