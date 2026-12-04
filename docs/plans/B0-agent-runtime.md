# B0 — Agent runtime

Status: B0-0001–0005 implemented and reviewed; PRs #1–#3 merged. Owner-reported live new-thread and same-thread resume probes both exit 0 (2026-12-04); see ../research/B0-owner-smoke.md. Formatting applied directly to main by explicit owner authorization. Owner authorizes B1; run cumulative validation on clean updated main before starting B1. Unexercised live behavior remains recorded as limitations.

Authorities: ../product/baseline.md, ../product/roadmap.md, ../decisions/README.md, ../decisions/B0-owner-review.md, ../architecture/baseline.md, ../research/bootstrap-runner.md and AGENTS.md.

Goal: establish a verified, bounded Codex App Server client and adapter independent of task persistence, Git workspace orchestration or scheduler. Prove the protocol with deterministic fake-process tests and a separate owner-run real smoke. No implementation of B1 features.

| Task | Effort | Scope |
| --- | --- | --- |
| B0-0001 | medium | Read-only protocol research, implementation choice and contract |
| B0-0002 | high | Subprocess transport and lifecycle |
| B0-0003 | medium | Adapter sessions, turns, events and usage |
| B0-0004 | high | Capabilities, approvals, steer/interrupt and smoke entrypoint |
| B0-0005 | high | Review fixes: outcome, approvals, workspace identity, unknown/fatal state, shared controls and CLI |

Model metadata uses gpt-6-luna, observed in EPS task specs; owner may override via --model/--effort if installed CLI differs. These defaults are not a statement of current model availability.

## Run

From clean updated main, with configured Codex CLI, Python and Rust:
```sh
./task.py --doctor
./scripts/validate.sh
./task.py next --dry-run
./task.py next
```

All five tasks share batch/b0 worktree. Review each task and use next only after its gate passes. No changes to task spec while active. B0-0001 owner review has been resolved in R1–R7. Before B0-0005, sync the amended main into batch/b0 with an ancestry-preserving merge (not rebase or squash); task.py requires task bytes to match. Do not rerun or rewrite the validated research task. The host task.py validates candidate changes, commits them, revalidates the committed result and pushes the exact validated batch HEAD. The owner creates/reuses a single draft PR manually. Review existing dirty changes before --validate-only --commit-existing; retry failed push with --publish-only. Human owns review and merge.

## Exit gate

Automated gate: all five task validations pass, including the review-fix regressions; cumulative cargo fmt/clippy/test; fake-server regressions for handshake, streaming, request correlation, lifecycle, errors, explicit interactive/unattended policy, safe approvals, interruption, token events, thread identity, compatibility and recovery. Test queue saturation, slow approval handlers and unknown outcomes without deadlock, silent critical-event loss or blind retries. No provider usage in tests.

Separate human acceptance gate before merging B0 or authorizing B1: run the documented opt-in live smoke on the reviewed batch/b0 binary against installed Codex. Confirm version, model, session creation, turn events, actual supported telemetry, stop/restart and same-thread resume; verify unsupported capability handling, effective sandbox/approval/network policy and version compatibility. Record any safety property not exercised; schema evidence alone is not proof of enforcement. Use disposable isolated workspace and innocuous prompt; no sensitive data, no elevated permissions. No real smoke in worker, CI or automatic validation. If live gate fails or is unexecuted, B0 is not accepted; record actual blocker and fix before B1. The Python runner only records local automated validation, not owner acceptance.

No task management/persistence, multi-agent integrations, daemon, cloud, workspace scheduling or TUI in B0.
