---
{"id":"B0-0001","codex":{"model":"gpt-6-luna","effort":"medium"},"depends_on":[],"preflight":[["rustc","--version"],["cargo","--version"]],"validation":[["bash","scripts/validate.sh"]]}
---
# Protocol research and architecture spike

## Context and objective
Establish the actual Codex App Server protocol and choose the smallest maintainable implementation. Read AGENTS.md, D1–D12, architecture baseline, B0 plan and imported task.py. The installed Codex version and generated schema take precedence over assumptions. This is a research task, not a full client implementation.

## Scope and implementation stages
1. Inspect task.py source and document its behavior, assumptions and parity requirements (sessions, approval/sandbox/network flags, worktrees, validation, token fields, resume, CLI/error behavior). Distinguish limitations from intended semantics.
2. Record installed Codex version and official upstream documentation/source reference (version, tag or commit if obtainable). Inspect available non-agent CLI help and supported schema generation; generate schema if available without starting a model session. Record command, schema location/hash and key request/result/notification shapes. Store concise versioned protocol notes and only the schema artifacts needed for reproducibility; no massive generated tree by default.
3. Inventory initialize/initialized, transport framing, IDs, response/error envelopes, server requests, notifications, thread start/read/resume, turn start/completion/failure, interruption/steering, structured output, model discovery, usage and rate limits. Distinguish stable, experimental, unsupported and unverified. Record exact shapes and event ordering assumptions with source references. Inspect approval/user-input methods and sandbox semantics; never assume approval modes or elevate permissions.
4. Evaluate upstream Rust client availability, compatibility, license, dependency footprint and process ownership; choose reuse or minimal implementation with concrete rationale. Define proposed module boundary, async/runtime and serialization dependencies and test strategy. No speculative multi-agent API.
5. Produce docs/research/codex-app-server.md and a concise runtime implementation decision under docs/decisions/. Provide contract examples for B0-0002–0004 and note any blockers requiring owner review. Include how a fake stdio process can exercise the chosen approach. Do not start a real model turn.

## Constraints / out of scope
Read-only CLI commands such as --version, --help and supported schema generation are permitted; no nested agent invocation, live Codex session, credential access, paid operation, runtime implementation, task scheduler, SQLite or workspace engine. If local schema cannot be generated, disclose reason and distinguish upstream reference from local verification. If critical protocol facts cannot be established, leave explicit blocker rather than fabricate. Do not edit later task specifications or active runner.

## Acceptance criteria / Definition of Done
- Versioned audit and protocol inventory exist, with exact sources and verified/unverified distinction.
- Clear transport/client decision including dependencies, ownership, shutdown, event routing and approval risks.
- Protocol facts needed by B0-0002–0004 are established or explicit owner-blocking gaps identified; no claim of live model verification.
- Existing cumulative validation passes; report commands and results. Clean scoped local commit only after success, otherwise preserve blocker.

## Execution report
Record inspected version/commands, source refs, decision, risks, test outcomes, unverified capabilities and commit.
