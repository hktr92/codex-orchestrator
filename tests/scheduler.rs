use codex_orchestrator::{
    execution::{self, RunOptions},
    project::Project,
    scheduler::{self, EvidenceStore},
    state::{ExecutionRecord, ExecutionStatus, RepositoryState, ValidationRecord},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(strategy: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "b2-plan-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("tasks")).unwrap();
        fs::write(root.join("AGENTS.md"), "fixture\n").unwrap();
        let config = format!(
            "schema_version=1\ntasks_dir=\"tasks\"\nbase_branch=\"main\"\nremote=\"origin\"\n[workspace]\nstrategy=\"{strategy}\"\n[defaults]\nmodel=\"fixture-model\"\neffort=\"medium\"\n[policy]\nnetwork=false\napproval_mode=\"never\"\n[commands]\npreflight=[]\nvalidation=[[\"/bin/true\"]]\n[runtime]\nstartup_timeout_seconds=5\nrequest_timeout_seconds=5\nshutdown_timeout_seconds=2\n"
        );
        fs::write(root.join("orchestrator.toml"), config).unwrap();
        for (id, deps) in [
            ("B1-0001", "[]"),
            ("B2-0001", "[\"B1-0001\"]"),
            ("B2-0002", "[\"B2-0001\"]"),
            ("B2-0003", "[\"B1-0001\"]"),
        ] {
            let body = format!(
                "---\n{{\"id\":\"{id}\",\"codex\":{{}},\"depends_on\":{deps},\"preflight\":[],\"validation\":[[\"/bin/true\"]]}}\n---\nTask {id}.\n"
            );
            fs::write(root.join(format!("tasks/{id}.md")), body).unwrap();
        }
        let fixture = Self { root };
        fixture.git(&["init", "-b", "main"]);
        fixture.git(&["config", "user.name", "Fixture"]);
        fixture.git(&["config", "user.email", "fixture@example.invalid"]);
        fixture.git(&["add", "."]);
        fixture.git(&["commit", "-m", "fixture base"]);
        fixture
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn project(&self) -> Project {
        Project::load(&self.root).unwrap()
    }

    fn record_validated(&self, project: &Project, task_id: &str, commit: &str) {
        let task = project
            .tasks
            .iter()
            .find(|task| task.metadata.id == task_id)
            .unwrap();
        let effective = project.effective(task, None, None).unwrap();
        let policy = policy_digest_for_fixture(project, &effective.validation);
        let evidence = serde_json::json!({
            "schema_version": 2,
            "task_id": task_id,
            "spec_sha256": task.sha256,
            "validation_policy_sha256": policy,
            "commit_head": commit
        })
        .to_string();
        let workspace_id = format!("workspace-{task_id}");
        let revision_id = format!("revision-{task_id}");
        let execution_id = format!("execution-{task_id}");
        let mut state = RepositoryState::open(&self.root).unwrap();
        if !state.record_exists("projects", "project").unwrap() {
            state
                .create_project("project", self.root.to_str().unwrap())
                .unwrap();
        }
        state
            .create_workspace(
                &workspace_id,
                "project",
                self.root.to_str().unwrap(),
                Some("main"),
                Some(commit),
            )
            .unwrap();
        state
            .create_task_revision(
                &revision_id,
                "project",
                task_id,
                &task.sha256,
                &task.bytes,
                &task.sha256,
            )
            .unwrap();
        state
            .create_execution(ExecutionRecord {
                id: &execution_id,
                workspace_id: &workspace_id,
                task_revision_id: &revision_id,
                model: "fixture-model",
                effort: "medium",
                policy: "{}",
                code_head: Some(commit),
            })
            .unwrap();
        state
            .transition_execution(&execution_id, ExecutionStatus::Running)
            .unwrap();
        state
            .transition_execution(&execution_id, ExecutionStatus::AgentSucceeded)
            .unwrap();
        state
            .record_validation(ValidationRecord {
                id: &format!("evidence-{task_id}"),
                execution_id: &execution_id,
                task_revision_id: &revision_id,
                policy_revision: &policy,
                code_head: commit,
                command: "[\"/bin/true\"]",
                exit_code: Some(0),
                evidence: evidence.as_bytes(),
            })
            .unwrap();
    }

    fn plan(&self, branch: Option<&str>) -> scheduler::TaskPlan {
        let project = self.project();
        let store = EvidenceStore::open(&self.root).unwrap();
        scheduler::plan(&project, &self.root, branch, &store).unwrap()
    }
}

fn policy_digest_for_fixture(project: &Project, commands: &[Vec<String>]) -> String {
    let path = project.root.join("orchestrator.toml");
    let metadata = fs::metadata(&path).unwrap();
    let mut file_hash = Sha256::new();
    file_hash.update(b"file\0");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file_hash.update((metadata.permissions().mode() & 0o111).to_be_bytes());
    }
    file_hash.update(fs::read(path).unwrap());
    let local_file = format!("{:x}", file_hash.finalize());
    let canonical = serde_json::to_vec(&serde_json::json!({
        "argv": commands,
        "timeout_seconds": project.config.runtime.command_timeout_seconds,
        "local_files": {"orchestrator.toml": local_file}
    }))
    .unwrap();
    format!("{:x}", Sha256::digest(canonical))
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn cross_prefix_requires_base_integration_and_selection_is_sorted() {
    let fixture = Fixture::new("existing-checkout");
    let project = fixture.project();
    let base = fixture.git(&["rev-parse", "HEAD"]);
    fixture.record_validated(&project, "B1-0001", &base);
    let plan = fixture.plan(Some("main"));
    assert_eq!(plan.eligible_ids, ["B2-0001", "B2-0003"]);
    assert_eq!(plan.next.as_deref(), Some("B2-0001"));

    let separate = Fixture::new("existing-checkout");
    let project = separate.project();
    separate.git(&["checkout", "-b", "unmerged"]);
    fs::write(separate.root.join("tracked"), "unmerged\n").unwrap();
    separate.git(&["add", "tracked"]);
    separate.git(&["commit", "-m", "unmerged prerequisite"]);
    let unmerged = separate.git(&["rev-parse", "HEAD"]);
    separate.record_validated(&project, "B1-0001", &unmerged);
    let blocked = separate.plan(Some("main"));
    assert!(!blocked.eligible_ids.contains(&"B2-0001".to_owned()));
    assert!(
        blocked.tasks["B2-0001"]
            .blocked_reasons
            .iter()
            .any(|reason| reason.contains("dependency B1-0001"))
    );
}

#[test]
fn remote_tracking_integration_is_accepted_and_detached_head_uses_local_base() {
    let fixture = Fixture::new("batch-worktree");
    fixture.git(&["checkout", "-b", "batch/b2"]);
    fs::write(fixture.root.join("tracked"), "prerequisite\n").unwrap();
    fixture.git(&["add", "tracked"]);
    fixture.git(&["commit", "-m", "prerequisite candidate"]);
    let tested = fixture.git(&["rev-parse", "HEAD"]);
    fixture.git(&["update-ref", "refs/remotes/origin/main", &tested]);
    let project = fixture.project();
    fixture.record_validated(&project, "B1-0001", &tested);
    let plan = fixture.plan(None);
    assert!(plan.eligible_ids.contains(&"B2-0001".to_owned()));

    let detached = Fixture::new("existing-checkout");
    detached.git(&["checkout", "--detach"]);
    assert_eq!(detached.plan(None).next.as_deref(), Some("B1-0001"));
    detached.git(&["branch", "-D", "main"]);
    let project = detached.project();
    let store = EvidenceStore::open(&detached.root).unwrap();
    assert!(
        scheduler::plan(&project, &detached.root, None, &store)
            .unwrap_err()
            .contains("missing ref refs/heads/main")
    );
}

#[test]
fn same_prefix_ancestor_is_eligible_before_merge_and_stale_spec_is_visible() {
    let fixture = Fixture::new("batch-worktree");
    let project = fixture.project();
    let base = fixture.git(&["rev-parse", "HEAD"]);
    fixture.record_validated(&project, "B1-0001", &base);
    fixture.git(&["checkout", "-b", "batch/b2"]);
    fs::write(fixture.root.join("tracked"), "batch\n").unwrap();
    fixture.git(&["add", "tracked"]);
    fixture.git(&["commit", "-m", "batch change"]);
    let batch_head = fixture.git(&["rev-parse", "HEAD"]);
    fixture.record_validated(&project, "B2-0001", &batch_head);
    let plan = fixture.plan(None);
    assert!(plan.eligible_ids.contains(&"B2-0002".to_owned()));

    fs::write(
        fixture.root.join("tasks/B1-0001.md"),
        "---\n{\"id\":\"B1-0001\",\"codex\":{},\"depends_on\":[],\"preflight\":[],\"validation\":[[\"/bin/true\"]]}\n---\nChanged task body.\n",
    )
    .unwrap();
    let stale = fixture.plan(None);
    assert!(
        stale.tasks["B1-0001"]
            .blocked_reasons
            .iter()
            .any(|reason| reason.contains("stale task specification"))
    );
}

#[test]
fn read_only_plan_skips_validated_tasks_and_absent_state_stays_absent() {
    let fixture = Fixture::new("existing-checkout");
    let db = fixture
        .root
        .join(".git/orchestrator-task-state/runtime.sqlite3");
    let plan = fixture.plan(Some("main"));
    assert!(!db.exists());
    assert_eq!(plan.next.as_deref(), Some("B1-0001"));
    let project = fixture.project();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    fixture.record_validated(&project, "B1-0001", &head);
    let done = fixture.plan(Some("main"));
    assert!(done.tasks["B1-0001"].validated);
    assert!(!done.eligible_ids.contains(&"B1-0001".to_owned()));
    assert_eq!(done.next.as_deref(), Some("B2-0001"));
}

#[test]
fn next_dry_run_cli_is_read_only_and_reports_sorted_selection() {
    let fixture = Fixture::new("existing-checkout");
    let output = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
        .args(["next", "--root"])
        .arg(&fixture.root)
        .arg("--dry-run")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("eligible: B1-0001"));
    assert!(stdout.contains("next: B1-0001"));
    for action in ["status", "plan"] {
        let output = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
            .args(["tasks", action, "--root"])
            .arg(&fixture.root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("next: B1-0001"));
    }
    assert!(
        !fixture
            .root
            .join(".git/orchestrator-task-state/runtime.sqlite3")
            .exists()
    );
}

#[test]
fn cli_rejects_duplicate_missing_and_unknown_flags_or_commands() {
    let fixture = Fixture::new("existing-checkout");
    let binary = env!("CARGO_BIN_EXE_codex-orchestrator");
    let cases: &[&[&str]] = &[
        &["run", "--task", "B1-0001", "--task", "B2-0001"],
        &["next", "--root"],
        &["tasks", "status", "--unexpected"],
        &["unknown-command"],
    ];
    for args in cases {
        let output = Command::new(binary)
            .args(*args)
            .arg("--root")
            .arg(&fixture.root)
            .output()
            .unwrap();
        assert!(!output.status.success(), "accepted invalid args: {args:?}");
    }
}

#[tokio::test]
async fn dependency_failure_stops_before_provider_start() {
    let fixture = Fixture::new("existing-checkout");
    let result = execution::run(RunOptions {
        project_root: fixture.root.clone(),
        task_id: "B2-0001".into(),
        codex_executable: fixture.root.join("missing-provider"),
        interactive: false,
        model_override: None,
        effort_override: None,
    })
    .await;
    assert!(result.unwrap_err().contains("dependency B1-0001"));
    let state = RepositoryState::open(&fixture.root).unwrap();
    assert_eq!(state.count("executions").unwrap(), 0);
}

#[test]
fn stale_policy_evidence_is_reported() {
    let fixture = Fixture::new("existing-checkout");
    let project = fixture.project();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    fixture.record_validated(&project, "B1-0001", &head);
    let config = fs::read_to_string(fixture.root.join("orchestrator.toml")).unwrap();
    fs::write(
        fixture.root.join("orchestrator.toml"),
        config.replace(
            "validation=[[\"/bin/true\"]]",
            "validation=[[\"/bin/false\"]]",
        ),
    )
    .unwrap();
    let stale = fixture.plan(Some("main"));
    assert!(
        stale.tasks["B1-0001"]
            .blocked_reasons
            .iter()
            .any(|reason| reason.contains("stale validation policy"))
    );
}

#[test]
fn unresolved_execution_blocks_planning() {
    let fixture = Fixture::new("existing-checkout");
    let project = fixture.project();
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == "B2-0002")
        .unwrap();
    let mut state = RepositoryState::open(&fixture.root).unwrap();
    state
        .create_project("project", fixture.root.to_str().unwrap())
        .unwrap();
    state
        .create_workspace(
            "workspace",
            "project",
            fixture.root.to_str().unwrap(),
            Some("main"),
            None,
        )
        .unwrap();
    state
        .create_task_revision(
            "revision",
            "project",
            &task.metadata.id,
            &task.sha256,
            &task.bytes,
            &task.sha256,
        )
        .unwrap();
    state
        .create_execution(ExecutionRecord {
            id: "pending",
            workspace_id: "workspace",
            task_revision_id: "revision",
            model: "fixture-model",
            effort: "medium",
            policy: "{}",
            code_head: None,
        })
        .unwrap();
    let plan = fixture.plan(Some("main"));
    assert!(
        plan.tasks["B1-0001"]
            .blocked_reasons
            .iter()
            .any(|reason| reason.contains("unresolved execution status queued"))
    );
}

#[test]
fn fully_validated_graph_is_distinct_from_no_ready_work() {
    let fixture = Fixture::new("existing-checkout");
    let project = fixture.project();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    for task_id in ["B1-0001", "B2-0001", "B2-0002", "B2-0003"] {
        fixture.record_validated(&project, task_id, &head);
    }
    let plan = fixture.plan(Some("main"));
    assert!(plan.all_done);
    assert!(plan.eligible_ids.is_empty());
    assert!(plan.next.is_none());
}

#[tokio::test]
async fn imported_merged_prerequisite_requires_explicit_historical_revalidation() {
    let fixture = Fixture::new("batch-worktree");
    let legacy_head = fixture.git(&["rev-parse", "HEAD"]);
    fixture.git(&["branch", "batch/b1", &legacy_head]);
    fixture.git(&["commit", "--allow-empty", "-m", "integrated base"]);
    let mut state = RepositoryState::open(&fixture.root).unwrap();
    let source = state.paths().state_dir.join("usage.sqlite3");
    let legacy = rusqlite::Connection::open(&source).unwrap();
    legacy.execute_batch("CREATE TABLE runs(id INTEGER PRIMARY KEY,task TEXT NOT NULL,worktree TEXT NOT NULL,branch TEXT NOT NULL,model TEXT NOT NULL,effort TEXT NOT NULL,mode TEXT NOT NULL,started REAL NOT NULL,ended REAL,session TEXT,result TEXT NOT NULL DEFAULT 'running',exit_code INTEGER,validation_seconds REAL,head TEXT,pr INTEGER); CREATE TABLE turns(run_id INTEGER NOT NULL,ordinal INTEGER NOT NULL,input_tokens INTEGER,cached_input_tokens INTEGER,output_tokens INTEGER,reasoning_output_tokens INTEGER,PRIMARY KEY(run_id,ordinal)); CREATE TABLE verified(task TEXT NOT NULL,head TEXT NOT NULL,worktree TEXT NOT NULL,verified_at REAL NOT NULL,PRIMARY KEY(task,head));").unwrap();
    legacy
        .execute(
            "INSERT INTO verified VALUES('B1-0001',?1,'/old/tree',1.0)",
            [&legacy_head],
        )
        .unwrap();
    drop(legacy);
    assert!(fixture.plan(None).next.is_none());
    let before = fs::read(&source).unwrap();
    state.import_legacy(&source).unwrap();
    assert!(fixture.plan(None).next.is_none());
    drop(state);
    let tested = codex_orchestrator::historical::revalidate(
        &fixture.root,
        "B1-0001",
        &legacy_head,
        "fixture owner",
    )
    .await
    .unwrap();
    assert_eq!(tested, fixture.git(&["rev-parse", "HEAD"]));
    let plan = fixture.plan(None);
    assert!(plan.tasks["B1-0001"].validated);
    assert_eq!(plan.next.as_deref(), Some("B2-0001"));
    let state = RepositoryState::open(&fixture.root).unwrap();
    assert_eq!(state.count("executions").unwrap(), 0);
    assert_eq!(state.count("historical_evidence").unwrap(), 1);
    assert_eq!(fs::read(source).unwrap(), before);
}

#[test]
fn changed_requirements_need_owner_admission_bound_to_current_head() {
    let f = Fixture::new("existing-checkout");
    let base = f.git(&["rev-parse", "HEAD"]);
    f.record_validated(&f.project(), "B1-0001", &base);
    let spec = f.root.join("tasks/B1-0001.md");
    fs::write(
        &spec,
        fs::read_to_string(&spec).unwrap() + "\nRevised requirements.\n",
    )
    .unwrap();
    f.git(&["commit", "-am", "revision"]);
    let plan = f.plan(None);
    let r = &plan.tasks["B1-0001"];
    assert!(r.revision_required && !r.eligible);
    assert!(scheduler::admit_revision(&f.root, "B1-0001", &r.spec, &r.policy, &base).is_err());
    scheduler::admit_revision(&f.root, "B1-0001", &r.spec, &r.policy, &r.target_head).unwrap();
    assert!(f.plan(None).tasks["B1-0001"].eligible);
    f.git(&["commit", "--allow-empty", "-m", "head moved"]);
    assert!(f.plan(None).tasks["B1-0001"].revision_required);
}
#[test]
fn retired_batch_diagnostics_follow_integrated_evidence() {
    let f = Fixture::new("batch-worktree");
    f.git(&["branch", "batch/b1"]);
    f.git(&["commit", "--allow-empty", "-m", "integrated"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    f.record_validated(&f.project(), "B1-0001", &head);
    let plan = f.plan(None);
    let r = &plan.tasks["B1-0001"];
    assert!(r.validated);
    assert_eq!(r.target_ref, "refs/heads/main");
    assert_eq!(r.target_head, head);
    assert!(
        !r.blocked_reasons
            .iter()
            .any(|s| s.contains("not an ancestor"))
    );
    assert_eq!(plan.next.as_deref(), Some("B2-0001"));
    assert!(!f.plan(Some("batch/b1")).tasks["B1-0001"].validated);
}
