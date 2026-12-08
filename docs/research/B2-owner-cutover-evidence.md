# B2 owner cutover evidence

Owner-reported on 2026-12-08, using clean integrated main at `7f6a1ac80a211a5c23ee955c6a903f84328a20ee` (PR #5 merged; branch head `5a6ce4a6b27f87ab47c008cd578fdb485c4fda37`). Remote merge identity verified through GitHub. All local evidence below is from the owner's reported terminal output, not independently executed by the reviewer.

- `bash scripts/validate.sh`: 6 Python tests, 107 Rust tests, formatting and Clippy all passed.
- `cargo install --path . --locked --force --bin codex-orchestrator`: success; installed v0.1.0; help includes B2 commands. `gh auth status`: authenticated for GitHub with SSH Git operations.
- Explicit `import-legacy`: 19 runs, 14 turns, 16 verified rows covering 14 tasks, zero orphan turns. Source SHA256 `ed95466bba70a8b40295f2bec24474fcf7e39ec68062593c3f1f1c8ea2c35dfe`; row digest `a2d9688300a5d90e59886eef132152c6117598debd7d48f9b4f53c76e59050aa`.
- Pre-revalidation dry-run correctly blocked every historical task. All 14 selected legacy commits passed ancestry and exact-spec comparison, then independent `revalidate-legacy` on integrated HEAD. Selected latest verified heads for B1-0005 and B2-0004.
- Final `next --dry-run`: 14 validated, eligible empty, next none, state all-done. Diagnostics also reported older retired batch refs cannot reach the newer integrated tested HEAD, even when the integrated fallback succeeded. This is contradictory presentation, not evidence that old branches were independently tested at the newer commit. Preserve ancestry semantics and resolve the reporting inconsistency in B3-0001.

Owner approves proceeding with B3 using the installed Rust binary. No more Python execution or mutation of the imported source. No claim that a real native model task, live recovery or real GitHub draft PR creation has been demonstrated. The first B3 task is a controlled live self-hosting gate; inspect its candidate, independently validate, publish and check report before continuing. If it fails, stop and reconcile. Do not reinstall from an unmerged worktree or replay via Python.
