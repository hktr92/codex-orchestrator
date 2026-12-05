# B1 — Single-task execution

Status: implementation gate PASS; the Python bootstrap remains the operational runner through B2. Rust B1 executes one explicitly selected task; no production cutover.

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

Gate evidence: `git diff --check` PASS; `bash scripts/validate.sh` PASS (Python runner tests, rustfmt check, Clippy with warnings denied, and locked Rust tests). The fake-runtime validation integration suite has six passing cases. No live model call was made.

## Host CLI and admission

Run the selected task first. It returns `agent-completed/unvalidated` only for an authoritative successful agent turn and prints its execution ID, workspace path and initial HEAD:

```sh
cargo run --locked -- run --root "$PWD" --task B1-0005 --codex codex
```

After the command returns, inspect the reported workspace diff and decide which paths belong to the task. Then explicitly admit only that exact path set. Repeat `--scope` once for each reviewed repository-relative path:

```sh
cargo run --locked -- validate --root "$PWD" --execution EXECUTION_ID \
  --admit --scope src/example.rs --scope tests/example.rs
```

`validate` refuses executions without `agent_succeeded`, changed branch/HEAD, changed spec or effective validation policy, dirty initial workspace, pre-existing index changes, path-scope mismatch, command failure, candidate mutation, or dirty/changed post-commit state. It stages only the reviewed paths with literal Git pathspecs. No changes returns `no-changes` and creates no validation evidence. A failed post-commit check leaves the scoped local commit in place and writes no verified evidence. No push or PR operation is performed.

Scope admission compares the complete Git-visible changed-path set with the exact reviewed set. It does not infer whether file contents are semantically related to the task, and ignored files are outside Git status evidence. Hosts must review the candidate diff before passing `--admit` and must resolve any ambiguity themselves.

## Validation evidence schema v1

`validation_evidence.evidence` contains UTF-8 JSON with these fields:

| Field | Meaning |
| --- | --- |
| `schema_version` | Evidence shape version (`1`) |
| `workspace_id` | Recorded workspace identity |
| `task_id`, `task_revision_id` | Canonical selected task and persisted revision |
| `spec_sha256` | SHA-256 of exact canonical Markdown bytes |
| `validation_policy_sha256` | SHA-256 of canonical JSON `{ "argv": <ordered command arrays>, "timeout_seconds": <effective request timeout> }` |
| `candidate_head`, `commit_head` | Initial candidate commit and exact independently validated commit |
| `reviewed_paths` | Sorted path set approved for staging |
| `candidate_commands`, `committed_commands` | Ordered argv, exit code, elapsed milliseconds, bounded stdout/stderr and error for each phase |
| `human_acceptance` | `null`; validation does not imply review, merge or acceptance |

Canonical policy JSON uses `serde_json` serialization of a fixed object with sorted keys; command order, argv element boundaries and timeout are preserved. The execution policy snapshot retains the resolved argv, timeout and digest; the linked task revision row retains the exact Markdown bytes. Evidence is inserted transactionally with the execution transition to `validated`, only after the committed HEAD passes checks and remains clean and unchanged. Historical validation evidence remains distinct from human acceptance; no legacy evidence is imported or upgraded.
