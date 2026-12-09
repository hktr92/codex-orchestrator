# Codex Orchestrator

A local-first, specification-driven engineering orchestrator built in Rust. Codex App Server is the first agent runtime. The host manages task selection, workspaces, execution history, independent validation and Git publication; the coding agent implements the selected task.

**Development status:** v0.1 in development. B0–B2 merged; B3 queued for self-hosted implementation. The historical migration and scheduler cutover gate passed. Live native task execution and GitHub publication are the next owner verification step.

## Install

Requirements: Linux/POSIX, Git, authenticated Codex CLI, authenticated GitHub CLI (`gh`) for batch publication, stable Rust supporting edition 2024, rustfmt, Clippy and Python 3 for the retained bootstrap tests.

From a clean reviewed checkout:

```sh
bash scripts/validate.sh
cargo install --path . --locked --bin codex-orchestrator
codex-orchestrator --help
gh auth status
```

Install the host outside the managed workspace. During self-hosting, keep the installed binary fixed until the next reviewed batch is merged and independently validated.

## Run a task

Run commands from the primary checkout on the updated configured base branch. The project configuration is `orchestrator.toml`; canonical task specifications live in `tasks/`.

```sh
codex-orchestrator tasks list
codex-orchestrator tasks plan
codex-orchestrator next --dry-run
codex-orchestrator next
```

`next` selects one eligible task in deterministic order. Live host phases, provider messages, exposed summaries, command/file progress and observed usage are streamed to stderr; the final execution report stays on stdout. Pass `--quiet` to `next`, `run`, `resume` or `continue` to suppress progress. Live output may contain sensitive task or command text; it is not a persisted transcript or comprehensive secret filter. Alternatively, explicitly select a ready task:

```sh
codex-orchestrator run --task B3-0001
```

An agent-completed turn is not a validated task. Inspect the reported workspace and all changed/untracked files, then use the exact execution ID:

```sh
codex-orchestrator candidate --execution EXECUTION_ID
git -C /path/to/reported/worktree status --short
git -C /path/to/reported/worktree diff
codex-orchestrator validate --execution EXECUTION_ID --admit \
    --scope path/to/reviewed-file.rs
```

The paths above are placeholders. Repeat `--scope` for every actually reviewed changed path, including untracked files after inspecting their contents. For an unchanged candidate omit scope. Do not blanket-admit an unreviewed candidate.

The host binds the candidate, independently validates it, creates the scoped commit (or validates unchanged HEAD), validates the exact committed result and publishes the batch branch. One draft pull request is created or reused once the branch has a validated commit ahead of base. Human review and merge remain explicit. No direct main push, force-push or automatic merge.

If publication fails after local validation:

```sh
codex-orchestrator publish-only --task B3-0001
```

This retries publication without another model turn.

## Recovery

```sh
codex-orchestrator sessions --task B3-0001
codex-orchestrator reconcile --execution EXECUTION_ID
codex-orchestrator candidate --execution EXECUTION_ID
```

Review the candidate and provider history before choosing a recovery action:

```sh
codex-orchestrator resume --execution EXECUTION_ID --review-candidate-sha256 DIGEST
codex-orchestrator continue --execution EXECUTION_ID --review-candidate-sha256 DIGEST
codex-orchestrator abandon --execution EXECUTION_ID --review-candidate-sha256 DIGEST --reason "owner rejected candidate"
```

Resume retains the owned provider thread; continuation creates a new session in the same execution lineage. Abandonment retains files and evidence. These require known terminal provider history and the applicable task, policy, workspace and candidate checks. A fresh App Server may read a persisted thread as notLoaded. Recovery may load it without starting a model turn, but still requires the exact recorded terminal history and confirmed idle state before proceeding. Do not blindly retry an unknown provider outcome.

If validation failed after a host commit, exact committed recovery may be available:

```sh
codex-orchestrator validate-commit --execution EXECUTION_ID --head EXACT_HOST_COMMIT --admit
```

See [recovery design](docs/research/B2-recovery.md) for constraints and unresolved cases.

## Reports and diagnostics

```sh
codex-orchestrator agent doctor
codex-orchestrator agent models
codex-orchestrator logs --execution EXECUTION_ID --limit 100
codex-orchestrator report --task B3-0001
codex-orchestrator report --format json
codex-orchestrator report --format csv
```

The Rust host stores repository-scoped execution state in the Git common directory under `orchestrator-task-state/runtime.sqlite3`. Linked worktrees share state and repository exclusion. Logs are bounded; known credential-shaped lines are redacted, but this is not exhaustive secret detection. Read-only inspection does not create an absent state database.

Usage observations distinguish last-turn and cumulative provider snapshots. Resumed provider threads are deduplicated and missing measurements remain unknown. Tokens are not quota balances or monetary spend; worker claims and human acceptance are separate from host validation.

## Legacy bootstrap

The Python runner built B0–B2. It remains a fallback/reference, not the primary development workflow. The real history has been imported and explicitly revalidated on integrated main; do not repeat the migration or run Python against stale state after native execution.

- [B2 cutover runbook](docs/research/B2-cutover.md)
- [Owner cutover evidence](docs/research/B2-owner-cutover-evidence.md)
- [Bootstrap compatibility notes](docs/research/bootstrap-runner.md)

## Roadmap

| Batch | Scope | Status |
| --- | --- | --- |
| B0 | Agent runtime and protocol | Merged |
| B1 | Single-task lifecycle and validation | Merged |
| B2 | Runner parity, recovery, reporting and publication | Merged; historical cutover passed |
| B3 | Structured outcomes, adaptive effort, budgets and continuous supervision | Queued |
| B4 | Fiscally migration and release | Planned |

Adaptive effort, continuous execution and automatic scope admission are planned B3 features, not promises about the currently installed B2 binary. Parallel agents, additional runtimes and TUI/desktop are outside v0.1.

## Engineering documentation

- [Current B3 plan](docs/plans/B3-autonomous-execution.md)
- [Product baseline](docs/product/baseline.md)
- [Feature registry](docs/product/feature-registry.md)
- [Roadmap](docs/product/roadmap.md)
- [Architecture baseline](docs/architecture/baseline.md)
- [Approved decisions](docs/decisions/README.md)
- [Task specification format](tasks/README.md)
- [Engineering instructions](AGENTS.md)
