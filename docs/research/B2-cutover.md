# Owner cutover runbook

Do not import the real Python history while B2 is being built or validated with task.py. The source must be quiescent and final. No automatic cutover.

1. Review and merge PR #5 preserving ancestry. In the clean updated main checkout run `bash scripts/validate.sh`. Record the actual revision and test output. If checks fail, stop.
2. Install outside the managed checkout: `cargo install --path . --locked` (ensure Cargo bin directory is on PATH). Record `git rev-parse HEAD`, `command -v codex-orchestrator`, `codex-orchestrator --help` and `gh auth status`. Use a disposable fixture for any live turn until owner approves first real B3 execution.
3. Stop all Python/Rust workers. Acquire no separate manual lock around the CLI (it takes the shared flock). Resolve the source and import once:
   ```sh
   COMMON="$(git rev-parse --path-format=absolute --git-common-dir)"
   codex-orchestrator import-legacy --root "$PWD" --source "$COMMON/orchestrator-task-state/usage.sqlite3"
   codex-orchestrator report --root "$PWD" --format json > /tmp/orchestrator-history.json
   jq '.legacy_imports[].rows.verified[] | {task,head}' /tmp/orchestrator-history.json
   ```
   Inspect source counts, run history, commits, spec bytes and ancestry. Raw legacy rows are not D12 evidence. A changed source blocks Rust execution; do not overwrite or delete history to force admission.
4. For each explicitly reviewed historical prerequisite, select the exact legacy verified commit containing the current task spec. Revalidate on clean integrated main:
   ```sh
   export CARGO_TARGET_DIR="$HOME/.cache/codex-orchestrator-cutover-target"
   codex-orchestrator revalidate-legacy --root "$PWD" --task B0-0001 --legacy-head EXACT_SHA --owner OWNER --admit
   ```
   Repeat for each owner-approved ID, through B2-0004 as required. The external target cache avoids rebuilding from scratch and leaving ignored build files in each detached validation checkout. The command creates a detached validation worktree at the exact base HEAD and stores new evidence only after independent checks. It attempts non-forced cleanup; inspect any retained workspace. If specs or policy diverge, stop for explicit reconciliation. No blanket trust switch. Historical evidence does not establish semantic correctness of historical code.
5. Inspect `codex-orchestrator tasks plan --root "$PWD"`, `codex-orchestrator next --root "$PWD" --dry-run` and reports. All B0–B2 tasks intended as done must show current verified evidence; no earlier task may be selected for replay. If any blocker remains, do not run next. Owner explicitly approves cutover and queues B3. Record exact installed revision, source digest, historical revalidation results and readiness output. B2 tests and this runbook are not proof that the owner's live cutover succeeded.
6. For Rust execution use `next` once; inspect `candidate --execution ID` and workspace diff, then `validate --execution ID --admit --scope PATH` for every reviewed path. With batch-worktree mode, validation triggers host Git/gh publication. If publication fails, local evidence remains; `publish-only --task ID` retries without model calls. The runner never merges or marks PR ready. Use recovery commands in B2-recovery.md rather than blind replay.
7. Fallback: stop Rust and inspect its execution/publication history and worktrees. Python does not know Rust's verified records; do not execute Python next on stale history. Explicitly reconcile each Rust-completed task into Python using owner-reviewed exact commit validation-only (no agent), preserving ancestry, before any fallback next. Never run both runners concurrently. If state or commits are ambiguous, stop and resolve manually rather than changing SQLite.

Review limitations: local compile and test execution are owner-side; no live provider call, real PR creation or actual legacy DB import was performed by reviewer. This runbook is a proposed owner workflow, not a cutover decision.

Offline integration fixture `tests/batch_flow.rs` exercises real batch worktree and local bare remote with a fake provider and fake GitHub identity/gh responses. It simulates an ambiguous PR create result after validated push and confirms publish-only reuses the PR without another provider turn. The reviewer has not run the fixture; it is part of the local acceptance gate.
