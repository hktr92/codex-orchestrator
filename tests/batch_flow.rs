#![cfg(unix)]
use codex_orchestrator::state::RepositoryState;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    parent: PathBuf,
    root: PathBuf,
    remote: PathBuf,
    bin: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let parent =
            std::env::temp_dir().join(format!("orch-batch-flow-{}-{stamp}", std::process::id()));
        let root = parent.join("repo");
        let remote = parent.join("remote.git");
        let bin = parent.join("bin");
        fs::create_dir_all(root.join("tasks")).unwrap();
        fs::create_dir_all(&bin).unwrap();
        fs::write(root.join("AGENTS.md"), "fixture\n").unwrap();
        fs::write(root.join("orchestrator.toml"),"schema_version=1\ntasks_dir=\"tasks\"\nbase_branch=\"main\"\nremote=\"origin\"\n[workspace]\nstrategy=\"batch-worktree\"\n[defaults]\nmodel=\"fixture-model\"\neffort=\"medium\"\n[policy]\nnetwork=false\napproval_mode=\"never\"\n[commands]\npreflight=[]\nvalidation=[[\"/bin/true\"]]\n[runtime]\nstartup_timeout_seconds=5\nrequest_timeout_seconds=5\nshutdown_timeout_seconds=2\n").unwrap();
        for (id, deps) in [("B3-0001", "[]"), ("B3-0002", "[\"B3-0001\"]")] {
            fs::write(root.join(format!("tasks/{id}.md")),format!("---\n{{\"id\":\"{id}\",\"codex\":{{}},\"depends_on\":{deps},\"preflight\":[],\"validation\":[[\"/bin/true\"]]}}\n---\nFixture.\n")).unwrap();
        }
        let fixture = Self {
            parent,
            root,
            remote,
            bin,
        };
        fixture.git(&["init", "-b", "main"]);
        fixture.git(&["config", "user.name", "Fixture"]);
        fixture.git(&["config", "user.email", "fixture@example.invalid"]);
        fixture.git(&["add", "."]);
        fixture.git(&["commit", "-m", "fixture"]);
        let out = Command::new("git")
            .args(["init", "--bare"])
            .arg(&fixture.remote)
            .output()
            .unwrap();
        assert!(out.status.success());
        fixture.git(&["remote", "add", "origin", fixture.remote.to_str().unwrap()]);
        fixture.git(&["push", "origin", "main"]);
        // Only identity discovery is simulated; all ref/ancestry/status/push operations
        // use real Git and the local bare remote. No network calls.
        fixture.script(
            "git",
            r#"#!/bin/sh
if [ "$1" = remote ] && [ "$2" = get-url ]; then
    printf '%s\n' https://github.com/fixture/repo.git
    exit 0
fi
exec "$REAL_GIT" "$@"
"#,
        );
        fixture.script("gh",r#"#!/bin/sh
set -eu
[ "$1" = pr ]
case "$2" in
list)
    if [ -f "$PR_STATE" ]; then
        head=$("$REAL_GIT" rev-parse HEAD)
        printf '[{"number":7,"state":"OPEN","isDraft":true,"headRefName":"batch/b3","headRefOid":"%s","baseRefName":"main","isCrossRepository":false,"headRepositoryOwner":{"login":"fixture"}}]\n' "$head"
    else printf '[]\n'; fi
    ;;
create)
    printf 'create\n' >> "$PR_STATE"
    # Simulate creation succeeding remotely but response failing.
    exit 1
    ;;
*) exit 9 ;;
esac
"#);
        fixture
    }
    fn script(&self, name: &str, body: &str) {
        let path = self.bin.join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn remote_head(&self, reference: &str) -> String {
        let out = Command::new("git")
            .arg("--git-dir")
            .arg(&self.remote)
            .args(["rev-parse", "--verify", reference])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn command(&self, args: &[&str]) -> Command {
        let path = std::env::var_os("PATH").unwrap();
        let real_git = std::env::split_paths(&path)
            .map(|p| p.join("git"))
            .find(|p| p.is_file())
            .unwrap();
        let paths = std::env::join_paths(
            std::iter::once(self.bin.clone()).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"));
        command
            .args(args)
            .arg("--root")
            .arg(&self.root)
            .env("PATH", paths)
            .env("REAL_GIT", real_git)
            .env("PR_STATE", self.parent.join("pr-state"))
            .env(
                "FAKE_APP_SERVER_MODE",
                fs::read_to_string(self.parent.join("mode"))
                    .unwrap_or_else(|_| "cli-completed-change".into()),
            );
        command
    }
    fn state(&self) -> RepositoryState {
        RepositoryState::open(&self.root).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.parent);
    }
}
fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn batch_worktree_full_flow_retries_publication_without_agent_replay() {
    let f = Fixture::new();
    check_publication_retry(&f, "B3-0001", "B3-0002", "b3");
}

#[test]
fn different_domains_share_an_explicit_batch_and_resume_after_publication() {
    let f = Fixture::new();
    for (legacy, id) in [("B3-0001", "MONEY-0001"), ("B3-0002", "LEDGER-0001")] {
        let old = f.root.join(format!("tasks/{legacy}.md"));
        let bytes = fs::read_to_string(&old)
            .unwrap()
            .replace("B3-0001", "MONEY-0001")
            .replace("B3-0002", "LEDGER-0001")
            .replacen('{', r#"{"batch":"WAVE-12","#, 1);
        fs::remove_file(old).unwrap();
        fs::write(f.root.join(format!("tasks/{id}.md")), bytes).unwrap();
    }
    let gh = fs::read_to_string(f.bin.join("gh")).unwrap();
    f.script("gh", &gh.replace("batch/b3", "batch/wave-12"));
    f.git(&["add", "tasks"]);
    f.git(&["commit", "-m", "explicit batch"]);
    f.git(&["push", "origin", "main"]);
    check_publication_retry(&f, "MONEY-0001", "LEDGER-0001", "wave-12");
}
fn check_publication_retry(f: &Fixture, first: &str, second: &str, batch: &str) {
    let branch = format!("refs/heads/batch/{batch}");
    let base = f.git(&["rev-parse", "HEAD"]);
    let dry = success(f.cli(&["next", "--dry-run"]));
    assert!(dry.contains(&format!("next: {first}")));
    assert!(!f.root.join(".git/orchestrator-task-state").exists());
    let run = success(f.cli(&["next", "--codex", env!("CARGO_BIN_EXE_fake_app_server")]));
    assert!(run.contains("agent-completed/unvalidated"));
    let id = run
        .lines()
        .find_map(|line| line.strip_prefix("execution_id: "))
        .unwrap();
    assert_eq!(f.remote_head(&branch), base);
    let worktree = f.parent.join(format!("repo-worktrees/{batch}"));
    assert!(worktree.join("src/generated.rs").is_file());
    let candidate = success(f.cli(&["candidate", "--execution", id]));
    assert!(candidate.contains("src/generated.rs"));
    let failed = f.cli(&[
        "validate",
        "--execution",
        id,
        "--admit",
        "--scope",
        "src/generated.rs",
    ]);
    assert_eq!(
        failed.status.code(),
        Some(6),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert_eq!(f.state().count("validation_evidence").unwrap(), 1);
    let head = f.git(&["rev-parse", &branch]);
    assert_eq!(f.remote_head(&branch), head);
    assert_eq!(f.remote_head("refs/heads/main"), base);
    let blocked = success(f.cli(&["next", "--dry-run"]));
    assert!(blocked.contains("publication pending"));
    assert!(blocked.contains("next: none"));
    success(f.cli(&["publish-only", "--task", first]));
    assert_eq!(
        fs::read_to_string(f.parent.join("pr-state")).unwrap(),
        "create\n"
    );
    assert_eq!(f.state().count("executions").unwrap(), 1);
    assert_eq!(f.state().count("provider_turns").unwrap(), 1);
    let dry = success(f.cli(&["next", "--dry-run"]));
    assert!(dry.contains(&format!("next: {second}")), "{dry}");
}

use serde_json::{Value, json};
impl Fixture {
    fn policy(&self, auto: bool) -> Value {
        let mut value: Value =
            serde_json::from_str(&success(self.cli(&["tasks", "check"]))).unwrap();
        value["max_attempts"] = json!(2);
        value["max_tasks"] = json!(2);
        if auto {
            for g in value["tasks"].as_object_mut().unwrap().values_mut() {
                g["paths"] = json!(["src/generated.rs"]);
            }
        }
        value
    }
    fn queue(&self, p: &Value, dry: bool) -> Output {
        let path = self.parent.join("policy.json");
        fs::write(&path, p.to_string()).unwrap();
        let mut args = vec![
            "run-queue",
            "--id",
            "q",
            "--codex",
            env!("CARGO_BIN_EXE_fake_app_server"),
            "--policy",
            path.to_str().unwrap(),
        ];
        if dry {
            args.push("--dry-run")
        }
        self.cli(&args)
    }
    fn summary(&self) -> Value {
        serde_json::from_str(&success(self.cli(&["queue-status", "--id", "q"]))).unwrap()
    }
    fn good_gh(&self) {
        self.script(
            "gh",
            &fs::read_to_string(self.bin.join("gh"))
                .unwrap()
                .replace("exit 1", "exit 0"),
        );
    }
}

#[test]
fn queue_preserves_pending_publication_and_reuses_pr() {
    let f = Fixture::new();
    let p = f.policy(true);
    success(f.queue(&p, true));
    assert!(!f.root.join(".git/orchestrator-task-state").exists());
    let failed = f.queue(&p, false);
    assert!(!failed.status.success(), "{:?}", failed);
    let st = f.summary();
    assert_eq!(st["attempts"][0]["publication"], "pending", "{st}");
    assert_eq!(st["attempts"][0]["status"], "validated");
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.state().count("provider_turns").unwrap(), 1);
    success(f.cli(&["publish-only", "--task", "B3-0001"]));
    success(f.queue(&p, false));
    let st = f.summary();
    assert_eq!(st["reason"], "all_done", "{st}");
    assert_eq!(
        st["attempts"][1]["commit"],
        f.remote_head("refs/heads/batch/b3")
    );
    assert_eq!(f.state().count("validation_evidence").unwrap(), 2);
    assert_eq!(
        fs::read_to_string(f.parent.join("pr-state")).unwrap(),
        "create\n"
    );
}

#[test]
fn manual_pause_restart_and_explicit_admission() {
    let f = Fixture::new();
    fs::write(f.parent.join("mode"), "cli-queue-item").unwrap();
    f.good_gh();
    let p = f.policy(false);
    success(f.queue(&p, false));
    let st = f.summary();
    assert_eq!(st["reason"], "manual_review", "{st}");
    assert_eq!(
        st["attempts"][0]["worker"]["report"]["status"],
        "implemented"
    );
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.state().count("provider_turns").unwrap(), 1);
    success(f.cli(&[
        "validate",
        "--execution",
        st["attempts"][0]["execution"].as_str().unwrap(),
        "--admit",
        "--scope",
        "src/generated.rs",
    ]));
    success(f.queue(&p, false));
    assert_eq!(f.summary()["attempts"][1]["task"], "B3-0002");
}
#[test]
fn queue_denies_unapproved_paths_and_unsupported_quota() {
    let f = Fixture::new();
    let mut p = f.policy(true);
    p["tasks"]["B3-0001"]["paths"] = json!(["tasks/B3-0001.md"]);
    assert!(!f.queue(&p, true).status.success());
    p["tasks"]["B3-0001"]["paths"] = json!(["src/other.rs"]);
    success(f.queue(&p, false));
    assert_eq!(f.summary()["reason"], "scope_mismatch");
    assert_eq!(f.state().count("validation_evidence").unwrap(), 0);
    let f = Fixture::new();
    let mut p = f.policy(true);
    p["max_used_percent"] = json!(80);
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.summary()["reason"], "quota_unknown");
    assert_eq!(f.state().count("provider_turns").unwrap(), 0);
}
#[test]
fn queue_stops_at_exact_observed_budget_and_rechecks_after_restart() {
    let f = Fixture::new();
    f.good_gh();
    let mut p = f.policy(true);
    p["max_tokens"] = json!(13);
    for _ in 0..2 {
        assert!(!f.queue(&p, false).status.success());
        let st = f.summary();
        assert_eq!(st["reason"], "token_limit", "{st}");
        assert_eq!(st["tokens"]["observed"], 13);
        assert_eq!(f.state().count("provider_turns").unwrap(), 1);
    }
    p["max_tokens"] = json!(14);
    assert!(!f.queue(&p, false).status.success());
}
#[test]
fn queue_continues_incomplete_once_with_next_advertised_effort() {
    let f = Fixture::new();
    f.good_gh();
    fs::write(f.parent.join("mode"), "cli-queue-adaptive").unwrap();
    let mut p = f.policy(true);
    p["tasks"]["B3-0001"]["efforts"] = json!(["medium", "high"]);
    let out = f.queue(&p, false);
    let st = f.summary();
    assert_eq!(st["reason"], "attempt_limit", "{st} {out:?}");
    assert_eq!(st["attempts"][1]["previous"], st["attempts"][0]["attempt"]);
    assert_eq!(st["attempts"][1]["effort"], "high");
    assert_eq!(
        st["attempts"][1]["worker"]["report"]["status"],
        "implemented"
    );
    assert_eq!(f.state().count("validation_evidence").unwrap(), 1);
}

#[test]
fn ctrl_c_without_terminal_confirmation_keeps_reservation() {
    use std::{process::Stdio, thread, time::Duration};
    let f = Fixture::new();
    let p = f.policy(true);
    fs::write(f.parent.join("mode"), "cli-queue-wait").unwrap();
    let path = f.parent.join("policy.json");
    fs::write(&path, p.to_string()).unwrap();
    let mut child = f
        .command(&[
            "run-queue",
            "--id",
            "q",
            "--codex",
            env!("CARGO_BIN_EXE_fake_app_server"),
            "--policy",
            path.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let candidate = f.parent.join("repo-worktrees/b3/src/generated.rs");
    for _ in 0..500 {
        if candidate.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(20))
    }
    if !candidate.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("queue did not dispatch")
    }
    assert!(RepositoryState::lock_repository(&f.root).is_err());
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    for _ in 0..600 {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(20))
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("queue did not stop")
    }
    let st = f.summary();
    assert_eq!(st["reason"], "unknown", "{st}");
    assert!(candidate.is_file());
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.state().count("provider_turns").unwrap(), 1);
}

#[test]
fn successful_worker_cannot_override_a_wrong_answer() {
    let f = Fixture::new();
    let spec = f.root.join("tasks/B3-0001.md");
    fs::write(&spec,fs::read_to_string(&spec).unwrap().replacen('{',r#"{"acceptance":[{"criterion":"exact total","command":["/bin/echo","41"],"expected_stdout":"42\n"}],"#,1)).unwrap();
    f.git(&["commit", "-am", "pin expected total"]);
    f.git(&["push", "origin", "main"]);
    let p = f.policy(true);
    assert!(!f.queue(&p, false).status.success());
    let st = f.summary();
    assert_eq!(
        st["attempts"][0]["worker"]["report"]["status"],
        "implemented"
    );
    assert_eq!(st["attempts"][0]["status"], "validation_failed");
    assert_eq!(f.state().count("validation_evidence").unwrap(), 0);
    assert_eq!(
        f.remote_head("refs/heads/batch/b3"),
        f.git(&["rev-parse", "HEAD"])
    );
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.state().count("provider_turns").unwrap(), 1);
}

#[test]
fn overrun_and_duplicate_turn_identity_are_not_extra_budget() {
    let f = Fixture::new();
    f.good_gh();
    let mut p = f.policy(true);
    p["max_tokens"] = json!(12);
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.summary()["tokens"]["overrun"], true);
    let f = Fixture::new();
    f.good_gh();
    let p = f.policy(true);
    success(f.queue(&p, false));
    let st = f.summary();
    // Both fake sessions deliberately reuse the same provider thread and turn ID.
    assert_eq!(st["tasks_validated"], 2);
    assert!(st["tokens"]["observed"].is_null());
}

#[test]
fn dry_run_rejects_missing_criteria_and_capability_denial_never_dispatches() {
    let f = Fixture::new();
    assert!(!f.cli(&["tasks", "check", "--strict"]).status.success());
    let mut p = f.policy(true);
    p["tasks"]["B3-0001"]["efforts"] = json!(["medium", "xhigh"]);
    assert!(!f.queue(&p, false).status.success());
    assert_eq!(f.summary()["reason"], "unsupported_effort");
    assert_eq!(f.state().count("provider_turns").unwrap(), 0);
}
