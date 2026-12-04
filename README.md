# Codex Orchestrator

Working title for a local-first, deterministic, specification-driven software engineering orchestrator. Codex App Server is the first planned agent runtime; other runtimes may be added later.

## Bootstrap

The current implementation is the Python runner imported from EPS Ticketing. It will be used to build its Rust successor. The Rust executable starts as a scaffold.

Prerequisites: Linux/POSIX, Python 3, Git, an authenticated Codex CLI, Rust stable (edition 2024), rustfmt and Clippy.

```sh
./task.py --doctor
./scripts/validate.sh
./task.py B0-0001 --dry-run
./task.py B0-0001
```

Review B0-0001 evidence before continuing with ./task.py next. The runner uses batch worktrees, task-scoped sessions, independent validation and local SQLite telemetry. The bootstrap runner owns commit, exact-commit validation and batch push. Initial branch publication and draft PR creation remain manual. For reviewed pre-existing dirty changes run ./task.py TASK-ID --validate-only --commit-existing; after push failure run ./task.py TASK-ID --publish-only. No automatic main push or merge. Run from primary checkout on updated main. B0 is the only queued batch.

- [Product baseline](docs/product/baseline.md)
- [Feature registry](docs/product/feature-registry.md)
- [Roadmap](docs/product/roadmap.md)
- [Architecture baseline](docs/architecture/baseline.md)
- [Approved decisions](docs/decisions/README.md)
- [B0 implementation plan](docs/plans/B0-agent-runtime.md)
- [Bootstrap runner and compatibility](docs/research/bootstrap-runner.md)
- [Task specification format](tasks/README.md)
- [Engineering instructions](AGENTS.md)
