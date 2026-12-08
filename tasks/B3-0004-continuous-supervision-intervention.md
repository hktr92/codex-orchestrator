---
{"id":"B3-0004","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B3-0003"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Continuous execution, supervision and intervention

## Context and scope

Read AGENTS.md, docs/plans/B3-autonomous-execution.md, D1–D12, R1–R7, and relevant B2/source evidence. Implement only this task. Respect the immutable installed B2 host and active policy/spec files during self-hosting.

### Implementation

Compose the existing scheduler, host execution, recovery, validation, publication, typed outcomes, adaptive policy and resource gate into an explicit bounded sequential queue command (e.g. run-queue; retain next as one task). Require finite max tasks/attempts and duration, versioned effective policy, explicit invocation and durable run identity. Default manual admission: stop at completed-unvalidated candidate and give actionable commands, then owner may validate and resume queue. Do not implicitly change existing next semantics. Queue must acquire repository exclusion once or use an equivalent atomic ownership scheme with rechecks between steps; avoid nested flock deadlocks, concurrent Python/Rust runs and candidate takeover. On restart use persisted queue state, validate ownership/limits, reconcile unresolved provider history rather than automatically repeating side-effecting calls.

Optional explicit owner-authorized auto-admission for exact task IDs and finite repository-relative reviewed/allowed paths, with no wildcard blanket scope, no agent-provided scope authority, no pre-existing unrelated dirty changes, and bound candidate fingerprint/spec/policy/HEAD. Protect active specs, config, validation inputs, Git metadata and out-of-scope paths; stop on unexpected path or mutation. Use the same host validation and exact tree/commit independent checks as manual admission. Auto-admission is an owner-delegated mechanical permission, not proof of semantic relevance or human acceptance. Default disabled; never auto-admit arbitrary candidate or weaken R4/D12. If required admission cannot be expressed safely, stop for manual scope review. No automatic merge/ready/approval, no direct main push, no force push. Publication pending blocks affected queue, use publish-only without replay; stop on ambiguous remote state.

Provide explicit supervisor stop/pause/intervention behavior with durable reason/last execution and actionable resume/reconcile commands. Ctrl-C requests safe bounded interruption; unconfirmed provider terminal remains unknown and reserved. Preserve dirty candidate and evidence; no automatic destructive cleanup. Stop on no-ready vs all-done, finite bound, stale task/policy, unsupported capability, budget/quota, required human decision, failed validation or unknown provider, publication error. Only permitted bounded adaptive retry may proceed; no indefinite polling or automatic waiting for quota. Provide readable progress and summary (tasks validated, attempts, provider usage, publication/PR identity, blockers and next action), machine-readable status and read-only dry-run with no state creation.

### Acceptance

End-to-end offline multi-task actual batch-worktree fixture with fake provider, local bare remote and fake gh: manual pause/resume, explicitly pre-authorized exact-scope flow, rejected out-of-scope path, independent exact commit checks, next after publication, draft PR reuse, publication failure/retry without agent replay, finite budget/attempt stop, Ctrl-C unknown/interrupted state, crash/restart reservation and no overlapping execution. Verify existing CLI unchanged and Python shared exclusion. Document owner installation/review gate and exact controlled smoke commands; no production cutover/reinstall by worker. B4 remains unqueued.

## Definition of Done

Implement behavior and deterministic offline regression tests. Run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Report actual commands/results, changed paths, remaining work and limitations. No nested agent, real provider turn, real GitHub mutation, installation, active task/config/validator changes or live SQLite changes by worker. Do not stage, commit, push or merge. Leave scoped edits for installed B2 host admission, independent validation and publication. Do not implement later tasks early.
