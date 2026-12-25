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
        let path = std::env::var_os("PATH").unwrap();
        let real_git = std::env::split_paths(&path)
            .map(|p| p.join("git"))
            .find(|p| p.is_file())
            .unwrap();
        let paths = std::env::join_paths(
            std::iter::once(self.bin.clone()).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
            .args(args)
            .arg("--root")
            .arg(&self.root)
            .env("PATH", paths)
            .env("REAL_GIT", real_git)
            .env("PR_STATE", self.parent.join("pr-state"))
            .env("FAKE_APP_SERVER_MODE", "cli-completed-change")
            .output()
            .unwrap()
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
