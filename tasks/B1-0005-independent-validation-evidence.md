---
{"id":"B1-0005","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B1-0004"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Independent validation, host-owned commits and evidence

## Context and scope

Read AGENTS.md, docs/plans/B1-single-task-execution.md, D1–D12, R1–R7 and relevant existing code. Build only this task; later tasks own their listed functionality. Preserve prior behavior and public contracts unless a documented fix is necessary.

## Implementation and acceptance criteria

Complete single-task execution with deterministic independent validation. Record candidate workspace identity, initial clean HEAD, exact spec digest and effective validation-policy digest (ordered argv and applicable configuration, documented canonicalization). Validate candidate using host-run argv, capture results/duration, fail if commands fail or mutate unexpected state; no success on unknown agent outcome. Require explicit validated admission and scope review: only intended task changes in originally clean workspace, preserve pre-existing/unrelated edits and do not silently stage arbitrary files or agent commits. Document concrete scope policy and refuse ambiguity; don't claim semantic detection of unrelated changes. Host owns staging and commit; agent cannot write Git common metadata for this purpose. Refuse unexpected branch/HEAD/spec/policy change; no automatic rollback/destructive cleanup. If candidate checks pass, host commits scoped changes, reruns independent validation on exact committed HEAD, confirms clean unchanged HEAD and exact spec/policy, persists evidence transactionally only on success. A failed post-commit check leaves local commit but no verified evidence. No-change result handled explicitly. Do not push or create PR from Rust until B2.

Add offline end-to-end fixture from explicit task selection through preflight/runtime/commit/validation, with real temporary Git repository and fake provider. Test failed preflight, failed agent, unknown outcome, dirty pre-existing workspace, unexpected agent HEAD movement, failed candidate checks, failed postcommit checks, modified specs/policy, evidence exact HEAD and no unvalidated success. Validate historical evidence isn't confused with human acceptance; no legacy migration. Report actual results, artifact IDs and limitations. Update B1 documentation with exact CLI usage and evidence schema.

Acceptance: complete B1 exit gate in docs/plans/B1-single-task-execution.md. Existing Python bootstrap remains the operational runner. No live model calls in automated tests or worker; no cutover, DAG, remote publication or automatic merge.

## Definition of Done

Implement the specified behavior with deterministic offline regression tests; run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Do not weaken tests. No real model turns or nested agents, no modification of active task or legacy runner/state, no staging/commit/push by worker. Report files changed, actual checks/results and limitations. Host runner independently validates, commits and publishes its own batch branch.
