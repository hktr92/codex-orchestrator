use codex_orchestrator::project::Project;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

struct Fixture(PathBuf);
const EXPLICIT: &str = r#"
[repositories]
discovery = "explicit"
[repositories.members.ui]
path = "ui"
[repositories.members.api]
path = "api"
"#;
const SUBMODULES: &str = r#"
[repositories]
discovery = "submodules"
include = ["ui"]
"#;

fn git(path: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(path)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
fn init(path: &Path) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-b", "main"]);
    git(path, &["commit", "--allow-empty", "-m", "fixture"]);
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "orch-inventory-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("tasks")).unwrap();
        let f = Self(path);
        f.config("");
        f.task("");
        f
    }
    fn config(&self, extra: &str) {
        fs::write(
            self.0.join("orchestrator.toml"),
            format!(
                r#"schema_version = 1
tasks_dir = "tasks"
base_branch = "main"
remote = "origin"
[workspace]
strategy = "existing-checkout"
[defaults]
model = "fixture"
effort = "medium"
[policy]
network = false
approval_mode = "never"
[commands]
preflight = []
validation = []
[runtime]
startup_timeout_seconds = 5
request_timeout_seconds = 5
shutdown_timeout_seconds = 2
{extra}"#
            ),
        )
        .unwrap();
    }
    fn task(&self, scope: &str) {
        fs::write(self.0.join("tasks/UI-0001.md"),format!("---\n{{\"id\":\"UI-0001\",{scope}\"codex\":{{}},\"depends_on\":[],\"preflight\":[],\"validation\":[[\"true\"]]}}\n---\nFixture")).unwrap();
    }
    fn cli(&self, args: &[&str], ok: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
        String::from_utf8(if ok { out.stdout } else { out.stderr }).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn legacy_root_is_implicit_only_when_omitted() {
    let f = Fixture::new();
    assert!(
        f.cli(&["tasks", "show", "UI-0001"], true)
            .contains(r#"targets=["root"] context=[]"#)
    );
    for scope in [
        r#""targets":[],"#,
        r#""targets":null,"#,
        r#""context":["root"],"#,
        r#""targets":["api"],"#,
    ] {
        f.task(scope);
        assert!(Project::load(&f.0).is_err());
    }
}

#[test]
fn non_git_project_resolves_explicit_scopes_without_starting_execution() {
    let f = Fixture::new();
    init(&f.0.join("ui"));
    init(&f.0.join("api"));
    f.config(EXPLICIT);
    for scope in [
        "",
        r#""targets":[],"#,
        r#""targets":["ui","ui"],"#,
        r#""targets":["ui"],"context":["ui"],"#,
        r#""targets":["ui"],"context":["other"],"#,
    ] {
        f.task(scope);
        assert!(Project::inspect(&f.0).is_err(), "{scope}");
    }
    f.task(r#""targets":["ui"],"context":["api"],"#);
    let out = f.cli(&["tasks", "show", "UI-0001"], true);
    assert!(out.contains(r#"targets=["ui"] context=["api"]"#));
    assert!(f.cli(&["project", "show"], true).contains("repository=api"));
    f.task(r#""targets":["ui","api"],"#);
    assert!(
        f.cli(&["tasks", "show", "UI-0001"], true)
            .contains(r#"targets=["ui", "api"]"#)
    );
    for args in [
        &["run", "--task", "UI-0001"][..],
        &["next"],
        &["tasks", "plan"],
        &["publish-only", "--task", "UI-0001"],
    ] {
        assert!(f.cli(args, false).contains("inspection-only"));
    }
    assert!(!f.0.join(".git").exists());
    for name in ["ui", "api"] {
        assert!(!f.0.join(name).join(".git/orchestrator-task-state").exists());
    }
}
#[test]
fn aliases_and_subdirectories_are_not_independent_repositories() {
    let f = Fixture::new();
    let ui = f.0.join("ui");
    init(&ui);
    f.task(r#""targets":["ui"],"#);
    f.config(&EXPLICIT.replace("\"api\"", "\"ui\""));
    assert!(
        Project::inspect(&f.0)
            .unwrap_err()
            .contains("duplicate Git")
    );
    fs::create_dir(ui.join("src")).unwrap();
    f.config(&EXPLICIT.replace("\"api\"", "\"ui/src\""));
    assert!(
        Project::inspect(&f.0)
            .unwrap_err()
            .contains("checkout root")
    );
}

#[test]
fn only_committed_gitlinks_are_discovered_and_drift_is_visible() {
    let f = Fixture::new();
    init(&f.0);
    let source = Fixture::new();
    init(&source.0);
    f.config(SUBMODULES);
    f.task(r#""targets":["ui"],"#);
    git(
        &f.0,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.0.to_str().unwrap(),
            "ui",
        ],
    );
    assert!(
        Project::inspect(&f.0)
            .unwrap_err()
            .contains("committed gitlink")
    );
    git(&f.0, &["commit", "-m", "pin ui"]);
    assert!(f.cli(&["project", "show"], true).contains("drift=false"));
    git(
        &f.0.join("ui"),
        &["commit", "--allow-empty", "-m", "advance"],
    );
    assert!(f.cli(&["project", "show"], true).contains("drift=true"));
    let temp = Fixture::new();
    let dest = temp.0.join("drift");
    let err = PreparedWorkspace::prepare(&f.0, "UI-0001", &dest, TargetMode::Worktree)
        .err()
        .unwrap();
    assert!(err.contains("gitlink drift") && !dest.exists());
    for args in [
        &["validate", "--execution", "missing", "--admit"][..],
        &[
            "validate-commit",
            "--execution",
            "missing",
            "--head",
            "HEAD",
            "--admit",
        ],
        &["run", "--task", "UI-0001"],
        &["logs", "--task", "UI-0001"],
    ] {
        assert!(f.cli(args, false).contains("inspection-only"));
    }
    assert!(!f.0.join(".git/orchestrator-task-state").exists());
}

#[test]
fn task_source_can_live_in_a_read_only_member() {
    let f = Fixture::new();
    init(&f.0.join("ui"));
    init(&f.0.join("docs"));
    f.config(&EXPLICIT.replace("api", "docs"));
    f.task(r#""targets":["ui"],"context":["docs"],"#);
    fs::rename(f.0.join("tasks"), f.0.join("docs/tasks")).unwrap();
    let config = f.0.join("orchestrator.toml");
    let contents = fs::read_to_string(&config)
        .unwrap()
        .replace(r#"tasks_dir = "tasks""#, r#"tasks_dir = "docs/tasks""#);
    fs::write(config, contents).unwrap();
    let out = f.cli(&["tasks", "show", "UI-0001"], true);
    assert!(out.contains(r#"targets=["ui"] context=["docs"]"#));
    assert!(!f.0.join("docs/.git/orchestrator-task-state").exists());
}

use codex_orchestrator::{
    preparation::{PreparedWorkspace, TargetMode},
    state::RepositoryState,
    workspace::GitRepository,
};

fn sources() -> Fixture {
    let f = Fixture::new();
    init(&f.0.join("ui"));
    init(&f.0.join("api"));
    f.config(EXPLICIT);
    f.task(r#""targets":["ui"],"context":["api"],"#);
    f
}
#[test]
fn detached_workspace_uses_committed_blobs_isolated_from_dirty_sources() {
    let f = sources();
    let temp = Fixture::new();
    let dest = temp.0.join("work space");
    let api = f.0.join("api");
    fs::create_dir(api.join("src")).unwrap();
    fs::write(api.join("src/data"), b"\x00\xff\n").unwrap();
    fs::write(api.join(".gitattributes"), "src/data export-ignore\n").unwrap();
    git(&api, &["add", "src/data", ".gitattributes"]);
    git(&api, &["commit", "-m", "fixture"]);
    fs::write(api.join("src/data"), "dirty").unwrap();
    let w = PreparedWorkspace::prepare(&f.0, "UI-0001", &dest, TargetMode::Worktree).unwrap();
    assert_eq!(w.cwd(), dest.join("ui"));
    assert_eq!(w.writable_roots(), [dest.join("ui")]);
    assert_eq!(fs::read(dest.join("api/src/data")).unwrap(), b"\x00\xff\n");
    assert!(
        dest.join("api/src/data")
            .metadata()
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(!dest.join("api/.git").exists());
    for path in [dest.join("api"), dest.join("api/src")] {
        assert!(path.metadata().unwrap().permissions().readonly());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    assert!(dest.join(".orchestrator.json").is_file());
    assert_eq!(
        GitRepository::discover(w.cwd()).unwrap().common_dir,
        GitRepository::discover(f.0.join("ui")).unwrap().common_dir
    );
    assert!(RepositoryState::lock_repository(&api).is_err());
    fs::write(w.cwd().join("change"), "retained").unwrap();
    drop(w);
    assert!(RepositoryState::lock_repository(&api).is_ok());
    assert!(!f.0.join("ui/change").exists());
    assert!(PreparedWorkspace::prepare(&f.0, "UI-0001", &dest, TargetMode::Worktree).is_err());
    assert_eq!(
        fs::read_to_string(dest.join("ui/change")).unwrap(),
        "retained"
    );
}
#[test]
fn explicit_clone_has_no_remote_or_shared_metadata_and_omits_undeclared_members() {
    let f = sources();
    f.task(r#""targets":["ui"],"#);
    let temp = Fixture::new();
    let dest = temp.0.join("new");
    let json = f.cli(
        &[
            "project",
            "prepare",
            "--task",
            "UI-0001",
            "--destination",
            dest.to_str().unwrap(),
            "--independent-clones",
        ],
        true,
    );
    let summary: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(summary["agent_started"], false);
    let ui = dest.join("ui");
    assert!(ui.join(".git").is_dir());
    assert!(!ui.join(".git/objects/info/alternates").exists());
    let remotes = Command::new("git")
        .current_dir(&ui)
        .arg("remote")
        .output()
        .unwrap();
    assert!(remotes.status.success() && remotes.stdout.is_empty());
    assert!(!dest.join("api").exists());
}
#[test]
fn conflicts_and_unsafe_destinations_stop_before_materialization() {
    let f = sources();
    let temp = Fixture::new();
    let dest = temp.0.join("new");
    let lock = RepositoryState::lock_repository(f.0.join("ui")).unwrap();
    assert!(PreparedWorkspace::prepare(&f.0, "UI-0001", &dest, TargetMode::Worktree).is_err());
    assert!(!dest.exists());
    assert!(RepositoryState::lock_repository(f.0.join("api")).is_ok());
    drop(lock);
    assert!(
        PreparedWorkspace::prepare(&f.0, "UI-0001", &f.0.join("ui/new"), TargetMode::Worktree)
            .is_err()
    );
    #[cfg(unix)]
    {
        let api = f.0.join("api");
        std::os::unix::fs::symlink("../ui", api.join("link")).unwrap();
        git(&api, &["add", "link"]);
        git(&api, &["commit", "-m", "link"]);
        assert!(PreparedWorkspace::prepare(&f.0, "UI-0001", &dest, TargetMode::Worktree).is_err());
        assert!(!dest.exists());
    }
}

#[tokio::test]
async fn scoped_adapter_checks_start_resume_and_turn_roots() {
    use codex_orchestrator::{
        TransportConfig,
        codex::{AdapterError, ApprovalMode, CodexAdapter, RuntimePolicy, ThreadId},
    };
    let f = sources();
    f.task(r#""targets":["ui","api"],"#);
    let temp = Fixture::new();
    for (index, mode) in [
        "adapter-scoped",
        "adapter-scoped",
        "adapter-scoped-extra",
        "adapter-scoped-missing",
        "adapter-scoped-tmp",
        "adapter-scoped-duplicate",
    ]
    .iter()
    .enumerate()
    {
        let dest = temp.0.join(index.to_string());
        let w = PreparedWorkspace::prepare(&f.0, "UI-0001", &dest, TargetMode::Worktree).unwrap();
        let mut cfg = TransportConfig::new(env!("CARGO_BIN_EXE_fake_app_server"), dest.clone());
        cfg.args.push(format!("--mode={mode}"));
        let policy = RuntimePolicy {
            cwd: dest,
            mode: ApprovalMode::Unattended,
            network_access: false,
            model: "fixture".into(),
        };
        let mut adapter = CodexAdapter::connect_prepared(cfg, policy, w)
            .await
            .unwrap();
        let result = if index % 2 == 0 {
            adapter.start_thread().await.map(|_| ())
        } else {
            adapter.resume_thread(ThreadId("thr_fixture".into())).await
        };
        if index < 2 {
            result.unwrap();
            adapter
                .start_turn("offline fixture", None, None)
                .await
                .unwrap();
        } else {
            assert!(
                matches!(result, Err(AdapterError::PolicyConflict(_))),
                "{result:?}"
            );
            assert!(
                adapter
                    .start_turn("must not start", None, None)
                    .await
                    .is_err()
            );
        }
        adapter.shutdown().await;
    }
}
