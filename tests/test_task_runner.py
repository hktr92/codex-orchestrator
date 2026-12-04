"""Offline regression tests for bootstrap commit/publication; no real Codex or network."""
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / "task.py"
TASK = "B0-0001"


class RunnerPublicationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name)
        self.repo = root / "repo"
        self.remote = root / "origin.git"
        self.repo.mkdir()
        self.env = dict(os.environ, GIT_CONFIG_NOSYSTEM="1",
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_TERMINAL_PROMPT="0")
        self.git("init", "--bare", str(self.remote), cwd=root)
        self.git("init", "-b", "main")
        self.git("config", "user.name", "Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        shutil.copyfile(RUNNER, self.repo / "task.py")
        (self.repo / "tasks").mkdir()
        meta = {"id": TASK, "codex": {"model": "fixture", "effort": "medium"},
                "validation": [[sys.executable, "-c",
                                "from pathlib import Path; import sys; sys.exit(1 if Path('fail').exists() else 0)"]]}
        (self.repo / "tasks" / (TASK + "-fixture.md")).write_text(
            "---\n" + json.dumps(meta) + "\n---\n# Fixture\n")
        self.git("add", ".")
        self.git("commit", "-m", "initial")
        self.git("remote", "add", "origin", str(self.remote))
        self.git("push", "origin", "main")
        self.main_head = self.git("rev-parse", "HEAD").strip()
        self.wt = root / "repo-worktrees" / "b0"
        self.wt.parent.mkdir()
        self.git("worktree", "add", "-b", "batch/b0", str(self.wt), "main")
        fake_dir = root / "bin"
        fake_dir.mkdir()
        fake = fake_dir / "codex"
        fake.write_text("#!" + sys.executable + "\n"
                        "import json, pathlib, sys\n"
                        "sys.stdin.read()\n"
                        "pathlib.Path('agent-result').write_text('implemented')\n"
                        "for e in [{'type':'thread.started','thread_id':'fixture'},"
                        "{'type':'turn.started'}, {'type':'turn.completed','usage':{}}]:\n"
                        "    print(json.dumps(e), flush=True)\n")
        fake.chmod(0o755)
        self.env["PATH"] = str(fake_dir) + os.pathsep + self.env.get("PATH", "")

    def git(self, *args, cwd=None):
        return subprocess.check_output(["git", *args], cwd=cwd or self.repo,
                                       env=self.env, text=True, stderr=subprocess.STDOUT)

    def run_task(self, *args, expect=0):
        proc = subprocess.run([sys.executable, str(self.repo / "task.py"), TASK, *args],
                              cwd=self.repo, env=self.env, text=True,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30)
        self.assertEqual(proc.returncode, expect, proc.stdout)
        return proc.stdout

    def head(self):
        return self.git("rev-parse", "HEAD", cwd=self.wt).strip()

    def remote_head(self):
        return self.git("--git-dir=" + str(self.remote), "rev-parse",
                        "refs/heads/batch/b0").strip()

    def assert_main_unchanged(self):
        self.assertEqual(self.git("--git-dir=" + str(self.remote), "rev-parse",
                                  "refs/heads/main").strip(), self.main_head)

    def test_clean_agent_run_commits_validates_and_pushes(self):
        self.run_task()
        self.assertNotEqual(self.head(), self.main_head)
        self.assertEqual(self.remote_head(), self.head())
        self.assertEqual(self.git("status", "--porcelain", cwd=self.wt), "")
        self.assert_main_unchanged()

    def test_dirty_validate_requires_explicit_commit_authorization(self):
        (self.wt / "existing").write_text("reviewed")
        self.run_task("--validate-only", expect=3)
        self.assertEqual(self.head(), self.main_head)
        self.run_task("--validate-only", "--commit-existing")
        self.assertEqual(self.remote_head(), self.head())
        self.assertEqual(self.git("status", "--porcelain", cwd=self.wt), "")
        self.assert_main_unchanged()

    def test_validation_failure_does_not_commit_or_push(self):
        (self.wt / "fail").touch()
        self.run_task("--validate-only", "--commit-existing", expect=1)
        self.assertEqual(self.head(), self.main_head)
        self.assertEqual(self.git("ls-remote", "--heads", "origin", "batch/b0"), "")

    def test_dirty_resume_without_authorization_does_not_spend_model(self):
        (self.wt / "existing").write_text("owner edits")
        self.run_task("--continue", expect=2)
        self.assertFalse((self.wt / "agent-result").exists())
        self.assertEqual(self.head(), self.main_head)

    def test_push_failure_retains_validation_and_publish_only_retries(self):
        (self.wt / "existing").write_text("reviewed")
        hook = self.remote / "hooks" / "pre-receive"
        hook.write_text("#!/bin/sh\nexit 1\n")
        hook.chmod(0o755)
        self.run_task("--validate-only", "--commit-existing", expect=4)
        head = self.head()
        with sqlite3.connect(self.repo / ".git/orchestrator-task-state/usage.sqlite3") as db:
            self.assertEqual(db.execute("SELECT head FROM verified WHERE task=?", (TASK,)).fetchone()[0], head)
            self.assertEqual(db.execute("SELECT result, exit_code FROM runs ORDER BY id DESC LIMIT 1").fetchone(), ("validated", 4))
        hook.unlink()
        self.run_task("--publish-only")
        self.assertEqual(self.remote_head(), head)
        self.assertEqual(self.head(), head)
        self.assert_main_unchanged()

    def test_publish_only_refuses_unvalidated_head(self):
        self.run_task("--publish-only", expect=2)
        self.assertEqual(self.git("ls-remote", "--heads", "origin", "batch/b0"), "")


if __name__ == "__main__":
    unittest.main()
