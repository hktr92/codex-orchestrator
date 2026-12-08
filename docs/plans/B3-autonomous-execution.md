# B3 — Autonomous execution

Status: queued following owner approval of B2 cutover evidence at 7f6a1ac. B3 is developed by the installed B2 Rust host; B4 is not queued. Do not create additional numbered review tasks.

Authorities: AGENTS.md; D1–D12 and R1–R7; product roadmap and feature registry; B1/B2 plans; B2 owner cutover evidence; actual source and schema. Preserve B2 acceptance behavior. No second LLM, provider, daemon, parallel execution, TUI or Fiscally-specific integration.

| Task | Model / initial effort | Scope |
| --- | --- | --- |
| B3-0001 | gpt-6-luna / high | Typed outcomes, exact revision binding, actionable readiness |
| B3-0002 | gpt-6-luna / high | Deterministic bounded adaptive effort |
| B3-0003 | gpt-6-luna / high | Resource budgets and rate-limit admission |
| B3-0004 | gpt-6-luna / high | Bounded continuous queue, explicit admission and intervention |

## Operating constraints

The installed B2 host remains immutable until B3 merge, validation and owner reinstall. Workers may modify assigned Rust source and offline tests, not the live binary, live SQLite, imported legacy source, active specs, orchestrator.toml or scripts/validate.sh. This is intentional: the B2 policy fingerprint includes exact orchestrator.toml and directly referenced validator files. Changing them invalidates the historical evidence and can prevent the old host from validating B3. Keep new policy options backward compatible, opt-in and unused in the active project during self-hosting. Prefer explicit CLI options or optional policy loaded from an explicitly selected file with a versioned schema and digest. Do not silently change existing validation fingerprint semantics; if an incompatible change is genuinely necessary, stop and request owner migration approval.

The first B3 run is the controlled live gate. From updated primary main run next --dry-run, require B3-0001 and no historical task replay, then run next once. Inspect candidate and untracked files, explicitly admit exact paths using validate, observe verified commit, remote branch and draft PR, and inspect persisted execution/usage. Stop on unknown, policy or publication errors; use established B2 recovery. Repeat the manual B2 workflow for all four B3 tasks. Do not run newly authored orchestration code against the real project from a worker. All automated tests use fake provider, temporary Git/state and fake gh.

## B3 runtime contract

- Separate provider terminal state, structured worker report, host candidate state, independent validation, publication, and human acceptance. Agent report is untrusted evidence, not execution truth. No report can authorize Git operations or change task scope. Unknown, unsupported and malformed data stay explicit.
- Bind outcomes and decisions to exact task/spec, initial code, policy, attempt, provider thread/turn, candidate fingerprint and evidence. Record decisions before side-effecting calls. No auto-rewrite of specs, auto-revalidation of changed historical requirements, destructive reset or blind retry.
- Deterministic adaptive effort is opt-in and bounded by owner-defined allowed ordered effort levels advertised for the chosen model; default one attempt, no escalation. Same model and policy. Escalate only explicitly classified recoverable failures after known terminal/idle evidence and authorized candidate disposition. Do not treat malformed output, quota, denied approvals, unknown provider status or publication failure as a reason to burn more reasoning tokens.
- Resource admission distinguishes known observed usage, quota windows, wall time and estimated future consumption. Finite explicit task/attempt/time bounds, nullable usage, persisted policy decisions across restarts. No claim of hard per-turn token or monetary cap without provider support. Stop between attempts when budget exhausted or evidence unavailable for a configured required limit. No automated billing or reset.
- Continuous mode is explicit and finite; sequential repository lock, deterministic next selection, no nested lock acquisition, recheck all guards before each operation. Default stop after candidate for human review; opt-in owner-authored finite path-scope admission may automate exact candidate validation, never semantic acceptance. No automatic broad wildcard scope, agent-supplied scope authority, push to main, ready/approve/merge or automatic destructive recovery.
- Keep existing single-task CLI and conservative default behavior. Any new automatic policy must be explicitly enabled by the owner and independently audited. No configuration edits that invalidate B2 host evidence while developing B3.

## Exit gate

Cumulative offline suite covers structured reports and malformed/contradictory inputs; stale specification/policy/evidence and retired batch diagnostics; deterministic bounded escalation and refusal paths; missing/duplicate usage, quotas, expiry and restart-safe budgets; actual multi-task batch flow with fake provider, temporary bare remote/fake gh, explicit admission, interruption, stop/restart and publication retry without replay. Report real test output and limitations. Owner reviews and merges preserving ancestry, installs the exact reviewed B3 revision outside managed checkout, then runs a controlled B4 or disposable live smoke with finite policy. B3 code completion is not proof of live autonomous operation.
