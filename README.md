# Codex Orchestrator

Working title for a local-first, deterministic, specification-driven software engineering orchestrator. Codex App Server is the first planned agent runtime; other runtimes may be added later.

## Bootstrap

The current implementation is the Python runner imported from EPS Ticketing. It will be used to build its Rust successor. The Rust executable is a scaffold, not an implemented orchestrator.

Prerequisites: Linux/POSIX, Python 3, Git, an authenticated Codex CLI, Rust stable (edition 2024), rustfmt and Clippy.

```sh
python3 task.py --doctor
bash scripts/validate.sh
python3 task.py --report json
# Once approved task specifications exist:
# ./task.py next --dry-run
# ./task.py next
```

The runner uses batch worktrees, task-scoped sessions, independent validation and local SQLite telemetry. No automatic push or merge. Run from the primary checkout on updated main. No tasks are queued yet.

- [Product baseline](docs/product/baseline.md)
- [Architecture baseline](docs/architecture/baseline.md)
- [Bootstrap runner and compatibility](docs/research/bootstrap-runner.md)
- [Task specification format](tasks/README.md)
- [Engineering instructions](AGENTS.md)

Planning comes next. Do not treat the baseline as a finalized implementation plan.
