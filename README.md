# Codex Orchestrator

A local-first, specification-driven engineering orchestrator built in Rust. Codex App Server is the first agent runtime. The host manages task selection, workspaces, execution history, independent validation and Git publication; the coding agent implements the selected task.

**Development status:** v0.1 in development. B0–B2 merged. [B3 supervision and executable criteria](docs/supervision.md) are available for offline review and owner smoke testing. The historical migration and scheduler cutover gate passed. Live native task execution and GitHub publication are the next owner verification step.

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

## Task identity and checks

Use `codex-orchestrator tasks show LEDGER-0001` to inspect the effective branch and checks. Use `--help` on any command for the clap-generated options. Unknown or repeated switches fail, except that validation accepts multiple `--scope` paths. Probe options that affect a model turn require `--live-turn`.

A task ID has an uppercase ASCII key and a four-digit suffix. Keys start with a letter and may contain digits and single internal hyphens. The ID is at most 64 bytes. The filename must still start with that ID under the existing EPS naming rules.

In batch-worktree mode, numbered batches such as `B3-0001` and `B12-0001` keep branches `batch/b3` and `batch/b12`. Other IDs default to one branch per task. Set the optional `batch` key to share a branch and draft PR across domains. Choose a fresh key for a new PR after closing or merging an earlier batch. The runner still refuses unsafe reuse. Batch keys follow the same uppercase key rules with a 64-byte limit. Changing a task's metadata changes its specification digest.

Example frontmatter for a consumer using a locked Rust dependency follows.

```json
{
  "id": "LEDGER-0001",
  "batch": "WAVE-12",
  "codex": {},
  "depends_on": ["MONEY-0001"],
  "preflight": [["cargo", "tree", "--locked", "--offline", "-p", "typed-money@1.2.0"]],
  "validation": [["cargo", "test", "--locked"]],
  "acceptance": [
    {"criterion": "Reject mixed currencies", "command": ["cargo", "test", "--locked", "--test", "mixed_currencies"]}
  ]
}
```

- `depends_on` resolves local tasks only. For a separate producer repo, consume a reviewed release or pinned revision. Commit the lockfile and prepare the offline cache before running. For external artifacts, check a reviewed checksum manifest during preflight and validation. Preflight runs at execution time. Planning neither runs the commands nor schedules another repository.
- Optional acceptance checks run in declaration order after ordinary validation. Each needs a unique nonblank criterion and a nonempty command. A failed command blocks validation. A zero exit code cannot prove that the right assertions ran. Review test coverage and any criteria expressed only in prose.
- In the existing `[commands]` table of `orchestrator.toml`, set e.g. `validation_inputs = ["tests/oracle.json", "scripts/check-helper.sh"]` to include indirect files in the validation policy digest. Use repository-relative regular files without symlinks. Review changes to protected files separately. The runner does not infer a transitive dependency graph or provide an independent financial reviewer. Changing the config itself invalidates existing policy evidence. Leave the key absent on an active host until the migration is reviewed.

## Inspect a multi-repository project

Optional, read-only preview. Keep the existing schema v1 settings and add one
of the tables below to a separate test configuration. Adding a table to a live
project changes its validation policy and disables execution.

A project directory can contain `orchestrator.toml` and `tasks/` without being
a Git checkout. Relative member paths may also point to sibling checkouts.
Only use trusted configuration. Each member must resolve to a distinct Git
checkout root with a commit. Aliases, linked worktrees of the same repository
and overlapping member roots are rejected.

```toml
[repositories]
discovery = "explicit"
[repositories.members.ui]
path = "ui"
[repositories.members.api]
path = "api"
```

For a Git superproject, list initialized direct submodule paths instead.
Names accept ASCII letters, digits, underscores and hyphens. The committed
gitlinks in the parent HEAD determine the expected revisions. Inspection
reports a mismatch as `drift=true` and never fetches or updates submodules.

```toml
[repositories]
discovery = "submodules"
include = ["ui", "api"]
```

Add these fields to the task's existing JSON frontmatter.

```json
{
  "targets": ["ui"],
  "context": ["api"]
}
```

Targets declare intended write access. Context lists read-only inputs. A
registered project requires at least one target. Names must be registered and
unique across both lists. Without a repositories table, omitted targets still
mean `["root"]`. An explicit empty list or null is invalid. The task source
can reside in a member under the project root using e.g. `tasks_dir = "docs/tasks"`.

```sh
codex-orchestrator project show
codex-orchestrator tasks list
codex-orchestrator tasks show UI-0001
```

These commands inspect local configuration and checkouts. They do not prove
sandbox isolation or approve a revision. Scheduling, agent execution, state
operations and publication remain disabled for registered projects until
multi-repository isolation and recovery are implemented.

## Prepare a multi-repository workspace offline

Run from a trusted project with a repositories table. Choose a **new**
directory under an existing private parent outside Git checkouts and the
project. This command writes files, acquires repository locks and registers
detached worktrees. It starts no model, opens no runtime database and pushes
nothing.

```sh
codex-orchestrator project prepare --task UI-0001 --destination ../review-ui-01
```

- The first target becomes the working directory. Every target is a sibling
  checkout at its inspected HEAD. Add `--independent-clones` when sharing Git
  metadata is unacceptable. This uses local clones with independent object
  stores and removes the origin remote. The host never silently changes mode.
- Context directories contain read-only copies of committed blobs without
  Git metadata. Uncommitted files are excluded. Export attributes, checkout
  filters and executable bits are not applied to snapshots. Symlinks, nested
  gitlinks and submodule revision drift in participating repos stop preparation.
- The host acquires locks in Git common-directory order and releases them when
  preparation exits. The JSON summary and `.orchestrator.json` identify the task,
  spec digest, revisions and paths. These are inspection records only. Use a
  fresh destination for each attempt. A failed operation may leave a partial
  directory and registered worktrees. Inspect retained files before cleanup.
  Remove each clean linked worktree with `git -C SOURCE worktree remove TARGET`.
  Preserve any edits first. For disposable context copies, restore owner write
  permission on their directories before removing them.

The scoped adapter requests exactly the target roots with both temporary
directory exemptions disabled. Fake-server tests exercise the protocol.
Filesystem modes alone cannot enforce isolation against the owner. Linked
worktrees share Git metadata, and workspace-write does not restrict all reads.
The host still rejects multi-repository `run` and `next`. Before enabling them,
verify actual write denial for context, parent, temporary directories and Git
metadata on a supported host, then implement scoped admission and recovery.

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
