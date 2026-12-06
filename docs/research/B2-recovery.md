# B2 execution recovery

## Commands

Inspect sessions for one canonical task without creating or migrating runner state:

```sh
cargo run --locked -- sessions --root "$PWD" --task B2-0002
```

Ask the Codex App Server for the recorded thread history without starting a turn:

```sh
cargo run --locked -- reconcile --root "$PWD" --execution EXECUTION_ID
```

When the thread is idle and the recorded turn is completed, reconciliation prints the current candidate fingerprint and leaves the execution unresolved. Inspect the workspace diff, then bind that exact fingerprint after review:

```sh
cargo run --locked -- reconcile --root "$PWD" --execution EXECUTION_ID \
  --review-candidate-sha256 FINGERPRINT
```

Run the existing validation admission flow only after reviewing the candidate paths:

```sh
cargo run --locked -- validate --root "$PWD" --execution EXECUTION_ID \
  --admit --scope path/to/reviewed-file
```

Reconciliation takes the Python-compatible repository flock before opening mutable state. `sessions` opens an existing SQLite file read-only and returns no records when no database exists. Reconciliation records both accepted terminal history and rejected decisions in `reconciliation_events`. It never resets or deletes workspace files.

## Recovery matrix

| Observed state | Result |
| --- | --- |
| Provider session or turn ID is missing | Record rejection and keep execution reserved |
| Thread ID differs, thread is active, or idle status is absent | Record rejection and keep execution reserved |
| Recorded turn is absent or has a nonterminal status | Record rejection; absence is not failure |
| Turn is completed and no reviewed candidate fingerprint is supplied | Record provider completion, keep execution unknown and reserved |
| Turn is completed and the reviewed fingerprint matches the current candidate | Bind the candidate fingerprint and move to `agent_succeeded` |
| Turn is failed | Move to `agent_failed` with the provider history provenance |
| Turn is interrupted | Move to `interrupted` with the provider history provenance |
| Workspace, task bytes, branch, or initial HEAD differs | Record rejection and preserve all local changes |

A failed candidate validation can be explicitly retried with `validate --admit` after the same candidate and effective policy are rechecked. The earlier failure evidence remains in state.

## Current boundary

This task adds task-scoped inspection, non-model terminal-history reconciliation, and explicit retry of a failed validation for the exact bound candidate. It does not import legacy sessions, infer a candidate from completion alone, or treat a missing turn as failure. Review follow-up adds explicit same-thread resume, new-session continuation, terminal abandonment and exact host-commit recovery. Unknown or absent provider IDs remain reserved rather than guessed. Local validation and restart fixtures remain the acceptance gate. No live App Server or model call was used in tests.

## Review follow-up commands

Inspect the current Git-visible candidate and review the diff including untracked files before using its fingerprint:

```sh
codex-orchestrator candidate --execution ID
codex-orchestrator resume --execution ID --review-candidate-sha256 DIGEST
codex-orchestrator continue --execution ID --review-candidate-sha256 DIGEST
codex-orchestrator abandon --execution ID --review-candidate-sha256 DIGEST --reason "owner rejected candidate"
codex-orchestrator validate-commit --execution ID --head EXACT_HOST_COMMIT --admit
```

Resume/continue require the prior thread to be idle at the recorded terminal turn, exact task bytes, workspace identity, policy, and original HEAD. They create a new local attempt in the same execution. Resume uses the same provider thread; continue starts a new one. Recovery remains unattended and does not widen policy. Abandonment is a separately recorded disposition of a known terminal execution; it retains all files and evidence, and dirty workspaces still block reuse. Unknown/missing provider IDs fail closed. Exact host-commit recovery requires the parent/tree and reviewed candidate intent persisted before commit; it will not approve an arbitrary manually created commit. Failed validation history is append-only. A crash before provider IDs were persisted may still require owner-side investigation; never edit SQLite to manufacture resolution.
