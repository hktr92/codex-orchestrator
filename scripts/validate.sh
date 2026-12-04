#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
python3 -c 'import ast; from pathlib import Path; ast.parse(Path("task.py").read_text())'
python3 -m unittest discover -s tests -p 'test_task_runner.py'
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
