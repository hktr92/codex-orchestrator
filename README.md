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

## Rust execution history and reports

The Rust runner stores execution state under the Git common directory in `orchestrator-task-state/runtime.sqlite3`. Optional progress logs are SQLite rows capped at 1,000 per execution and 2 KiB per detail. Read recent progress or execution history without mutating state:

```sh
cargo run --locked -- logs --execution EXECUTION_ID --limit 100
cargo run --locked -- report --task B2-0003
cargo run --locked -- report --format json
cargo run --locked -- report --format csv --task B2-0003
```

Reports leave missing values null (CSV leaves them empty). Token snapshots are keyed by provider turn; repeated cumulative snapshots are not added, and a lower replayed cumulative value does not reduce the stored snapshot. Per execution, the latest cumulative snapshot from each provider session is combined; `usage_completeness` is `complete` only when every token field is present. Uncached input and cache-hit percentage are derived only when input and cached counts are both known. These are provider observations, not quota balances or spend. Human acceptance is always null until separately recorded. Validation duration is the sum of recorded candidate and committed command durations and stays null when unavailable. Logs contain phase/outcome and bounded error context, not model transcripts or environment data; known credential-shaped lines are redacted, which is not a guarantee of detecting every secret. Read-only report commands do not create an absent state database.

Use the Python bootstrap until the owner cutover gate has passed. See [B2 cutover runbook](docs/research/B2-cutover.md). The runner uses batch worktrees, task-scoped sessions, independent validation and local SQLite telemetry. The bootstrap runner owns commit, exact-commit validation and batch push. Initial branch publication and draft PR creation remain manual. For reviewed pre-existing dirty changes run ./task.py TASK-ID --validate-only --commit-existing; after push failure run ./task.py TASK-ID --publish-only. No automatic main push or merge. Run from primary checkout on updated main. B2 is the current batch; B3 remains unqueued until cutover approval.

- [Product baseline](docs/product/baseline.md)
- [Feature registry](docs/product/feature-registry.md)
- [Roadmap](docs/product/roadmap.md)
- [Architecture baseline](docs/architecture/baseline.md)
- [Approved decisions](docs/decisions/README.md)
- [B0 implementation plan](docs/plans/B0-agent-runtime.md)
- [Bootstrap runner and compatibility](docs/research/bootstrap-runner.md)
- [Task specification format](tasks/README.md)
- [Engineering instructions](AGENTS.md)
