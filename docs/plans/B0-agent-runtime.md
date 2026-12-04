# B0 — Agent runtime

Status: approved architecture; executable tasks queued. B0 is the only batch with detailed specifications.

Authorities: ../product/baseline.md, ../product/roadmap.md, ../decisions/README.md, ../architecture/baseline.md, ../research/bootstrap-runner.md and AGENTS.md.

Goal: establish a verified, bounded Codex App Server client and adapter independent of task persistence, Git workspace orchestration or scheduler. Prove the protocol with deterministic fake-process tests and a separate owner-run real smoke. No implementation of B1 features.

| Task | Effort | Scope |
| --- | --- | --- |
| B0-0001 | medium | Read-only protocol research, implementation choice and contract |
| B0-0002 | high | Subprocess transport and lifecycle |
| B0-0003 | medium | Adapter sessions, turns, events and usage |
| B0-0004 | high | Capabilities, approvals, steer/interrupt and smoke entrypoint |

Model metadata uses gpt-6-luna, observed in EPS task specs; owner may override via --model/--effort if installed CLI differs. These defaults are not a statement of current model availability.

## Run

From clean updated main, with configured Codex CLI, Python and Rust:
```sh
./task.py --doctor
./scripts/validate.sh
./task.py B0-0001 --dry-run
./task.py B0-0001
# Review result and protocol decisions before continuing:
./task.py next
```

All four tasks share batch/b0 worktree. Review each task and use next only after its gate passes. No changes to task spec while active. If B0-0001 requires an owner decision, stop; revise later specifications on main and sync batch before executing. Each task makes a scoped local commit after its checks, then task.py independently validates the committed result. Owner manually pushes the validated batch branch and creates/reuses a single draft PR until publication automation exists. Human owns review and merge.

## Exit gate

Automated gate: all four task validations pass; cumulative cargo fmt/clippy/test; fake-server regressions for handshake, streaming, request correlation, lifecycle, errors, safe approvals, interruption, token events, thread identity and recovery. No provider usage in tests.

Separate human acceptance gate before merging B0 or authorizing B1: run the documented opt-in live smoke on the reviewed batch/b0 binary against installed Codex. Confirm version, model, session creation, turn events, actual supported telemetry, stop/restart and same-thread resume; verify unsupported capability handling. Use disposable isolated workspace and innocuous prompt; no sensitive data, no elevated permissions. No real smoke in worker, CI or automatic validation. If live gate fails or is unexecuted, B0 is not accepted; record actual blocker and fix before B1. The Python runner only records local automated validation, not owner acceptance.

No task management/persistence, multi-agent integrations, daemon, cloud, workspace scheduling or TUI in B0.
