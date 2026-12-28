# Executable criteria and supervised queues

## Writing a task

Give each business rule an observable result. Use an independent fixture reviewed before implementation. For example, commit a file named `tests/input.txt` containing exactly `41` followed by LF. The program under test prints its successor. Add the following array to the task's JSON frontmatter.

```json
"acceptance": [
  {
    "criterion": "Return the successor of a positive integer",
    "command": ["cargo", "run", "--quiet", "--locked", "--bin", "successor", "--", "tests/input.txt"],
    "expected_stdout": "42\n",
    "oracles": {
      "tests/input.txt": "040316eca5e77dbb2212c1efe8b81cb23bc67ce0ac8cb5c9d902d98bd45ddfa1"
    }
  }
]
```

Commands run after ordinary validation. Exit status must be zero. Optional `expected_stdout` compares exact captured UTF-8 output, including whitespace. Use a nonblank value shorter than 8192 bytes without the replacement character. For larger results use a reviewed checker that emits a short verdict. Optional `oracles` pins regular repository files by lowercase SHA-256. Include the checker, expected results, fixtures and any indirect helpers. For shared inputs use `commands.validation_inputs` in reviewed project configuration. Changing pins modifies the task revision. Changing shared inputs modifies the validation policy.

`tasks check` checks the graph and current inputs and prints a policy template. `tasks check --strict` additionally requires at least one named executable criterion per task and an expected output or pin for every criterion. Neither executes commands, interprets Markdown nor proves a checker exercises the required behavior. The owner still reviews omissions, fixtures and test independence. Use trusted validation commands. File checks between commands cannot detect changes made and reversed inside a single process or protect external services, ignored files or undeclared dependencies.

`tasks plan` shows the effective ref, HEAD and hashes. For a retired merged branch the integrated base may supply newer evidence. A changed validated task or policy needs owner review. Use the exact current values from the plan after resolving dependency blockers.

```sh
codex-orchestrator admit-revision --task "$task" --spec "$spec" --policy "$policy" --head "$head"
```

This authorizes scheduling at that HEAD. It creates no successful validation evidence.

## Offline verification and owner smoke

Run `bash scripts/validate.sh` and `git diff --check`. The integration tests use temporary Git repositories, a bare local remote, simulated gh and a fake App Server. Keep the installed B2 runner fixed until owner review, merge, independent validation and explicit installation. A writable B3 open migrates runtime.sqlite3 to version 9. Back up the entire stopped state directory first. B2 cannot open v9. Use a separate disposable clone with its own Git common directory for smoke testing. A linked worktree shares the original state.

After review, use an approved binary outside the target checkout. The first three commands below do not start a provider. Review the generated file outside the repository and worktrees. Keep only the intended task IDs. Use a dedicated test remote because a live batch run can push a branch and create a draft PR.

```sh
codex-orchestrator tasks plan
codex-orchestrator tasks check > "$HOME/owner-smoke.json"
codex-orchestrator run-queue --id smoke-1 --policy "$HOME/owner-smoke.json" --dry-run

# Owner only, consumes provider quota
codex-orchestrator run-queue --id smoke-1 --policy "$HOME/owner-smoke.json" --codex codex
codex-orchestrator queue-status --id smoke-1
codex-orchestrator candidate --execution "$execution"
# Review the diff, then repeat --scope for each actual path
codex-orchestrator validate --execution "$execution" --admit --scope "$reviewed_path"
codex-orchestrator run-queue --id smoke-1 --policy "$HOME/owner-smoke.json"
```

The generated policy starts at one task, one attempt and 1800 seconds, with manual admission. Raising both counts to two permits a second ready task within that deadline. Reuse the same ID and unchanged policy bytes on restart. A new ID creates a separate budget. Keep IDs unique. Only one runner can hold the common repository lock. Queue execution is sequential, for single-repository configurations. `next` still selects one task. Multi-repository execution and parallel workers remain outside B3.

## Optional delegation

Within the generated version 1 policy retain each task's exact `spec` and `policy` digests. Empty or absent `paths` pauses for manual review. In batch-worktree mode only, a nonempty array such as `["src/successor.rs"]` authorizes precisely that final set of regular files. No wildcard, deleted file, symlink, config, active specification, Git metadata or protected validation input. For ambiguous changes keep manual review. Permission to admit these bytes does not establish semantic correctness. The host checks the candidate and validates the exact commit before publication. Review and merge remain manual.

An absent effort list uses the selected task effort once. Set `"efforts":["medium","high"]` only if medium is the task default and both levels are advertised. Order expresses the owner's permitted progression. Every step consumes a global attempt. Only a confirmed completed turn with a structured incomplete report, remaining work, a nonempty allowed subset of paths, unchanged candidate and verified idle history permits the next effort in a new session on the same model. Execution never retries validation failures or ambiguous turns automatically.

The audited 0.173.0 adapter requests a v1 output schema in queue mode. The final associated agent message carries version, status, summary, remaining and checks. A correlated completed final item can supply the report if the matched completed turn has empty items. Streaming text and historical messages have no authority. Worker statuses are implemented, incomplete, needs_input, blocked and failed. Missing, malformed, contradictory or oversized reports stop automation. Other runtime versions fail the queue capability gate. Older B2 rows have no structured outcome. Ordinary single runs still allow manual admission.

## Limits and recovery

- Required positive max_tasks, max_attempts and duration_seconds bound scheduling. Deadlines use epoch seconds and reject clock rollback relative to the last stored observation. Existing turn and command timeouts bound in-flight work.
- Optional max_tokens counts only complete, correlated per-turn observations, including cached input. Duplicate provider identities and incomplete observations give unknown. Cumulative session counts, quota percentages and bills are separate. A turn can overshoot. The next admission stops at or above the bound.
- Optional max_used_percent (1 through 100) requires a fresh account/rateLimits/read primary window and checks secondary when present. Unknown, malformed, expired or exhausted observations stop dispatch. Reset timestamps are in epoch seconds. No automatic waiting or account changes.
- Read queue-status JSON for attempts, previous IDs, worker claims, host disposition, counts, token overrun, current branch publication state and next action. Check the reason even after a successful CLI exit. manual_review, scope_mismatch, needs_input and no_change require inspection. all_done and no_ready are distinct. attempt_limit, task_limit, deadline, token_limit, usage_unknown and quota_unknown block further dispatch.
- Ctrl+C requests an interrupt during a turn or a pause between steps. Unconfirmed termination stays unknown. Inspect the candidate and use `codex-orchestrator reconcile --execution "$execution"` before any continuation. Never clear a reservation by deleting the database. A restart cannot automatically repeat the last unresolved attempt.
- If publication is pending, inspect the remote, then use `codex-orchestrator publish-only --task "$task"` and resume with the original ID. This reuses the draft PR without another model turn.
