---
{"id":"B3-0001","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B2-0004"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Structured outcomes and specification revision awareness

## Context and scope

Read AGENTS.md, docs/plans/B3-autonomous-execution.md, D1–D12, R1–R7, and relevant B2/source evidence. Implement only this task. Respect the immutable installed B2 host and active policy/spec files during self-hosting.

### Implementation

Audit actual App Server outputSchema support, terminal/response item shapes, existing AgentOutcome, RunReport, task revisions, attempt/turn state, validation and scheduler evidence. Introduce a versioned typed host outcome model and bounded structured worker report (e.g. implemented, needs_input, blocked, failed, incomplete; short summary, remaining work, checks claimed). Use the existing outputSchema capability only where advertised/supported; provide explicit compatibility fallback that cannot masquerade as structured success. Validate shape, size, provenance and correlation; consume only the final associated report, not arbitrary streaming text or historical replay. Do not use another LLM to classify. A worker claim about passing tests, completion, file scope or provider status is not authority.

Persist report and host disposition with task/spec digest, policy revision, workspace/initial HEAD, execution/attempt/session/turn identity, and candidate digest when applicable. Distinguish invalid/missing worker report from provider failure and unknown outcome; typed stable reason codes for automation, not string matching. Provider completed is only a completed model turn; host validation remains independently required. Preserve B2 CLI/manual admission behavior and read old rows without invented fields. Migrations transactional and restart safe.

Expose exact revision differences in task status/plan and reports. Changed spec/policy invalidates old evidence; record actual revision identities without editing old records. No automatic re-run or implicit approval for changed requirements: explicit owner resolution/admission of new revision, with current dependencies and scope checked; preserve old evidence. Do not alter active specs or weaken validation. Fix the contradictory retired merged batch diagnostics observed during B2 cutover: if successful evidence is reachable from integrated base but not retired branch, show the actual effective evidence target and dependency checks against that same target; do not misrepresent newer evidence as tested on old branch. Verify current active target and cross-batch ancestry separately; retain accurate stale/missing diagnostics.

### Acceptance

Offline fixtures for valid, absent, malformed, oversized, contradictory and wrong-turn reports; unknown terminal not success; stale spec/policy and explicit new revision admission; historical rows without structured fields; report round-trip after restart; retired merged batch diagnostics with newer integrated tested HEAD and next selection on new batch. All existing B2 tests continue to pass. Document schema and decision-reason vocabulary for B3-0002/0003/0004. No automatic retries or new admission authority in this task.

## Definition of Done

Implement behavior and deterministic offline regression tests. Run git diff --check and bash scripts/validate.sh (fmt, Clippy, locked tests and Python runner tests). Report actual commands/results, changed paths, remaining work and limitations. No nested agent, real provider turn, real GitHub mutation, installation, active task/config/validator changes or live SQLite changes by worker. Do not stage, commit, push or merge. Leave scoped edits for installed B2 host admission, independent validation and publication. Do not implement later tasks early.
