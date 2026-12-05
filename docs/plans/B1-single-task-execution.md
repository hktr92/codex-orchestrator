# B1 — Single-task execution

Status: owner-reported cumulative validation PASS at eab9f22; re-review accepted scoped offline/unattended B1 and PR #4 merged preserving ancestry at 59df8fc. Interactive terminal buffering and batch-worktree end-to-end coverage remain B2 requirements. The Python bootstrap remains the operational runner through B2. Rust B1 executes one explicitly selected task; no production cutover.

Authorities: AGENTS.md, ../decisions/README.md (D1–D12), ../decisions/B0-owner-review.md (R1–R7), ../architecture/baseline.md, ../product/roadmap.md, ../research/bootstrap-runner.md, ../research/B0-owner-smoke.md.

| Task | Effort | Scope |
| --- | --- | --- |
| B1-0001 | medium | Project configuration and canonical task discovery |
| B1-0002 | high | Persistent execution state, migrations, shared exclusion |
| B1-0003 | high | Git workspace and preflight |
| B1-0004 | high | Single-task lifecycle with runtime boundary |
| B1-0005 | high | Independent validation, host-owned commits and exact evidence |

All use gpt-6-luna; model availability checked by the runtime. Dependencies follow the roadmap. Keep contracts small and evolve them across these tasks; don't implement future tasks early. Existing B0 diagnostic CLI and fake tests remain operational.

## Exit gate

A fake-runtime fixture repository exercises explicit task discovery through preflight/runtime, persisted execution records, reviewed candidate validation, scoped host commit and independent validation of the exact committed HEAD. Negative fixtures cover failed preflight, failed and unknown agent outcomes, pre-existing dirty workspace, unexpected HEAD movement, failed candidate checks, failed post-commit checks, changed task specs and validation policy, exact path scope, and no-change handling. No live agent invocation, automatic remote publication, scheduler, legacy migration, recovery/retry engine, or TUI is part of B1. Validation evidence records exact task bytes by SHA-256 and the resolved validation-policy digest; it is not human acceptance. B2 adds DAG, recovery, reporting, legacy import, remote publication and cutover. Human reviews and merges the batch preserving ancestry.

Initial worker evidence: `git diff --check` PASS; `bash scripts/validate.sh` PASS (Python runner tests, rustfmt check, Clippy with warnings denied, and locked Rust tests). Review follow-up adds regression fixtures; these have not been independently compiled or executed by the reviewer. No live model call was made.

## Host CLI and admission

Run the selected task first. It returns `agent-completed/unvalidated` only for an authoritative successful agent turn and prints its execution ID, workspace path and initial HEAD:

```sh
# Select an explicitly approved dependency-free fixture task in a disposable repository.
cargo run --locked -- run --root "$FIXTURE_ROOT" --task FIXTURE-0001 --codex codex
```

After the command returns, inspect the reported workspace diff and decide which paths belong to the task. Then explicitly admit only that exact path set. Repeat `--scope` once for each reviewed repository-relative path:

```sh
cargo run --locked -- validate --root "$PWD" --execution EXECUTION_ID \
  --admit --scope src/example.rs --scope tests/example.rs
```

`validate` refuses executions without `agent_succeeded`, changed branch/HEAD, changed spec or effective validation policy, dirty initial workspace, pre-existing index changes, path-scope mismatch, command failure, candidate mutation, or dirty/changed post-commit state. It stages only the reviewed paths with literal Git pathspecs. A genuinely unchanged candidate can be explicitly admitted and independently validated at the original HEAD; no empty commit is created. A failed admitted validation records phase, command results, initial/observed HEAD and failure in `validation_failures`, and moves the execution to `validation_failed`. Failed post-commit checks preserve local commits but write no verified evidence. No push or PR operation is performed.

Scope admission compares the complete Git-visible changed-path set and a SHA-256 fingerprint of candidate bytes, executable bits, deletions and symlink targets persisted on agent completion. Re-read state under the shared lock before any validation or Git writes. Verify content again after candidate checks and staging, compare actual committed tree and single parent to the reviewed staged tree, then independently check the final HEAD. An unresolved execution owns its physical workspace across commands, even when clean. Do not retry failed admission or unresolved workspace work by deleting state; explicit reconciliation belongs to B2. It does not infer semantic relevance; ignored files, Git filters, external dependencies and manual concurrent mutation are not a hermetic security boundary. Hosts must inspect the candidate before admission.

## Validation evidence schema v2

`validation_evidence.evidence` contains UTF-8 JSON with these fields:

| Field | Meaning |
| --- | --- |
| `schema_version` | Evidence shape version (`2`) |
| `workspace_id` | Recorded workspace identity |
| `task_id`, `task_revision_id` | Canonical selected task and persisted revision |
| `spec_sha256` | SHA-256 of exact canonical Markdown bytes |
| `validation_policy_sha256` | SHA-256 of canonical JSON with ordered argv, effective command timeout and fingerprints of configuration plus directly referenced repository-local files |
| `candidate_head`, `commit_head` | Initial HEAD and exact independently validated commit |
| `candidate_sha256`, `commit_tree` | Bound candidate fingerprint and exact committed tree |
| `reviewed_paths` | Sorted path set approved for staging |
| `candidate_commands`, `committed_commands` | Ordered argv, exit code, elapsed milliseconds, bounded stdout/stderr and error for each phase |
| `human_acceptance` | `null`; validation does not imply review, merge or acceptance |

Canonical policy JSON uses `serde_json` serialization of a fixed object with sorted keys; command order, argv element boundaries and timeout are preserved. The execution policy snapshot retains the resolved argv, timeout and digest; the linked task revision row retains the exact Markdown bytes. Evidence is inserted transactionally with the execution transition to `validated`, only after the committed HEAD passes checks and remains clean and unchanged. Historical validation evidence remains distinct from human acceptance; no legacy evidence is imported or upgraded.

## Review follow-up decisions and limitations

- Preserve the original five task specs; reviewer fixes are commits on batch/b1. No B1-0006, no B2 implementation.
- State schema v2 adds a separate validation_failures table. Do not promote old unbound agent_succeeded records to validated; explicit reconciliation is required. Legacy Python database and lock convention remain unchanged.
- Policy digest includes orchestrator.toml and regular repository-local files directly referenced in validation argv (e.g. scripts/validate.sh). Project and selected workspace must agree. Changing those files during an execution invalidates admission; separate approved revision/reconciliation is needed. This is not a dependency scanner or hermetic sandbox: shell expressions, PATH executables, transitive scripts, toolchain/dependency behavior and ignored files remain trusted inputs.
- Shared bounded command runner is used for preflight and validation. Command, RPC, idle-turn, absolute-turn and shutdown timeouts are distinct. Interactive probes and execution share one bounded handler; unknown/missing command details, unsupported file-change approvals, and unavailable terminals are cancelled. Provider terminal status is separate from task outcome.
- Owner reports cumulative fmt/Clippy/tests and bootstrap exact-head validation passed; reviewer did not independently run Cargo. Existing Python validation evidence must not be manufactured or rewritten.
