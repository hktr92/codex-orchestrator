---
{"id":"B0-0004","codex":{"model":"gpt-6-luna","effort":"high"},"depends_on":["B0-0003"],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Runtime controls, capability discovery and owner smoke entrypoint

## Context and objective
Complete the minimal agent runtime needed for later orchestration, with explicit human control and a documented real smoke gate run by the owner outside the worker. Follow actual verified protocol, no assumed method availability.

## Scope and implementation stages
1. Discover models and supported reasoning efforts; expose account/rate-limit data and updates where supported. Represent unsupported/unknown values explicitly; never fabricate capabilities, quota, cost or reset credits. Do not consume reset credits or invoke account mutations.
2. Handle supported command/file approval and user-input requests with explicit typed request/response mapping. Default deny/cancel or safely stop when no interactive handler exists; do not approve implicitly. Unknown requests fail closed. Add minimal CLI interactive handling for supported controls where practical, with explicit user choice, clear action details and bounded cancellation. Keep permission policy conservative, no automatic escalation.
3. Implement interrupt and steer where supported; correlate active thread/turn; handle races against turn completion, failed interrupt and disconnect. Distinguish cancellation request from confirmed interruption.
4. Expose minimal diagnostic CLI commands under agent (doctor/models/probe, exact spelling documented). Doctor is non-model diagnostic. Models reads capabilities without starting a turn. Probe requires explicit opt-in to a live turn and uses an isolated disposable local workspace, innocuous prompt, conservative sandbox and no implicit approvals. Support explicit thread-ID resume for owner testing across process restarts. Do not run probe in this task, automatic tests or validation. If unsupported, document concrete limitations rather than claiming success.
5. Add fake-server tests for capability discovery, unavailable rate limits, explicit approval/denial/cancel, unknown request, user-input handling, interruption, steering and lifecycle races. Test CLI argument guard so live probe cannot run accidentally. Reuse transport and adapter tests.
6. Write docs/research/B0-owner-smoke.md with exact build/run commands, expected observations, explicit version/model and session evidence fields, safe cleanup and failure procedure. Owner must be able to run new thread, turn, restart and same-thread resume without invoking Python worker. Document which actual capability checks are required vs optional and any limitations.

## Constraints / out of scope
No real agent turn inside implementation session; no recursive Codex, credentials/logging secrets, account mutations, automatic paid/reset actions, task scheduling, persistent state or UI beyond diagnostics. No claim that real smoke passed. Owner gate is separate from task.py automated gate.

## Acceptance criteria / Definition of Done
- Supported controls and capability discovery implemented against verified shapes; unsupported methods explicitly reported.
- Approval defaults fail closed, interruption races and errors covered by fake tests.
- Opt-in owner smoke entrypoint and reproducible runbook exist; automatic validation does not spend model usage.
- Cumulative B0 fake tests, fmt/clippy/test and repository validation pass. Report live smoke as pending owner acceptance. Clean scoped local commit after success.

## Execution report
Record capabilities, tests, exact CLI commands, safety behavior, remaining limitations and commit. Live smoke: pending owner execution; do not fill evidence on owner's behalf.
