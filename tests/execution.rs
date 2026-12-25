use codex_orchestrator::{
    execution::{self, AgentOutcome, RunOptions},
    state::{ExecutionStatus, RepositoryState},
};
use std::{path::PathBuf, process::Command, time::SystemTime};
static RUNTIME_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    root: PathBuf,
    common: PathBuf,
}

impl Fixture {
    fn new(preflight: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "b1-execution-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("tasks")).unwrap();
        std::fs::write(root.join("AGENTS.md"), "Follow the fixture instructions.\n").unwrap();
        std::fs::write(
            root.join("orchestrator.toml"),
            r#"schema_version = 1
tasks_dir = "tasks"
base_branch = "main"
remote = "origin"
[workspace]
strategy = "existing-checkout"
[defaults]
model = "fixture-model"
effort = "medium"
[policy]
network = false
approval_mode = "never"
[commands]
preflight = []
validation = [["/bin/true"]]
[runtime]
startup_timeout_seconds = 5
request_timeout_seconds = 5
shutdown_timeout_seconds = 2
"#,
        )
        .unwrap();
        let preflight = if preflight.is_empty() {
            "[]".to_owned()
        } else {
            format!("[[\"{preflight}\"]]")
        };
        std::fs::write(
            root.join("tasks/B1-0001.md"),
            format!("---\n{{\"id\":\"B1-0001\",\"codex\":{{}},\"depends_on\":[],\"preflight\":{preflight},\"validation\":[[\"/bin/true\"]]}}\n---\nFixture task body.\n"),
        )
        .unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Fixture"]);
        git(&["config", "user.email", "fixture@example.invalid"]);
        git(&["add", "AGENTS.md", "orchestrator.toml", "tasks/B1-0001.md"]);
        git(&["commit", "-m", "fixture"]);
        let common = root.join(".git");
        Self { root, common }
    }

    async fn run(&self, mode: &str) -> Result<execution::RunReport, String> {
        self.run_task("B1-0001", mode).await
    }

    async fn run_task(&self, task_id: &str, mode: &str) -> Result<execution::RunReport, String> {
        let _guard = RUNTIME_ENV.lock().await;
        unsafe { std::env::set_var("FAKE_APP_SERVER_MODE", mode) };
        let result = execution::run(RunOptions {
            project_root: self.root.clone(),
            task_id: task_id.into(),
            codex_executable: PathBuf::from(env!("CARGO_BIN_EXE_fake_app_server")),
            interactive: false,
            model_override: None,
            effort_override: None,
        })
        .await;
        unsafe { std::env::remove_var("FAKE_APP_SERVER_MODE") };
        result
    }

    async fn reconcile(
        &self,
        execution_id: &str,
        mode: &str,
        reviewed_candidate_sha256: Option<&str>,
    ) -> Result<String, String> {
        let _guard = RUNTIME_ENV.lock().await;
        unsafe { std::env::set_var("FAKE_APP_SERVER_MODE", mode) };
        let result = execution::reconcile(execution::ReconcileOptions {
            project_root: self.root.clone(),
            execution_id: execution_id.to_owned(),
            codex_executable: PathBuf::from(env!("CARGO_BIN_EXE_fake_app_server")),
            reviewed_candidate_sha256: reviewed_candidate_sha256.map(str::to_owned),
        })
        .await;
        unsafe { std::env::remove_var("FAKE_APP_SERVER_MODE") };
        result
    }

    fn state(&self) -> RepositoryState {
        RepositoryState::open_common_dir(&self.common).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn successful_fake_turn_persists_distinct_correlated_records_as_unvalidated() {
    let fixture = Fixture::new("");
    let report = fixture.run("cli-completed").await.unwrap();
    assert_eq!(report.outcome, AgentOutcome::CompletedUnvalidated);
    assert!(
        report
            .provider_session_id
            .as_deref()
            .is_some_and(|id| id.starts_with("thr_"))
    );
    assert!(
        report
            .provider_turn_id
            .as_deref()
            .is_some_and(|id| id.starts_with("turn_"))
    );
    let state = fixture.state();
    assert_eq!(
        state.execution_status(&report.execution_id).unwrap(),
        Some(ExecutionStatus::AgentSucceeded)
    );
    assert_eq!(state.count("attempts").unwrap(), 1);
    assert_eq!(state.count("runtime_sessions").unwrap(), 1);
    assert_eq!(state.count("provider_turns").unwrap(), 1);
    assert_eq!(state.count("validation_evidence").unwrap(), 0);
    let _released_lock = state.try_lock().unwrap();
}

#[tokio::test]
async fn preflight_failure_never_starts_runtime_or_creates_execution() {
    let fixture = Fixture::new("false");
    let error = fixture.run("cli-completed").await.unwrap_err();
    assert!(error.contains("preflight failed"));
    assert_eq!(fixture.state().count("executions").unwrap(), 0);
}

#[tokio::test]
async fn cancelled_required_input_and_unknown_terminal_do_not_report_success() {
    let blocked = Fixture::new("");
    let report = blocked.run("cli-input").await.unwrap();
    assert_eq!(report.outcome, AgentOutcome::BlockedInput);
    assert_eq!(
        blocked
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::Unknown)
    );

    let unknown = Fixture::new("");
    let report = unknown.run("cli-unknown").await.unwrap();
    assert!(matches!(report.outcome, AgentOutcome::Unknown(_)));
    assert_ne!(
        unknown
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::AgentSucceeded)
    );
    let retry = unknown.run("cli-completed").await.unwrap_err();
    assert!(retry.contains("refusing an automatic replay"));
    assert_eq!(unknown.state().count("runtime_sessions").unwrap(), 1);
}

#[tokio::test]
async fn non_model_reconciliation_requires_terminal_idle_history_and_keeps_unreviewed_candidate_unknown()
 {
    let fixture = Fixture::new("");
    let report = fixture.run("cli-unknown").await.unwrap();
    let result = fixture
        .reconcile(&report.execution_id, "cli-reconcile-completed", None)
        .await
        .unwrap();
    assert!(result.contains("candidate remains unknown"));
    let fingerprint = result.rsplit(' ').next().unwrap();
    assert_eq!(fingerprint.len(), 64);
    fixture
        .reconcile(
            &report.execution_id,
            "cli-reconcile-completed",
            Some(fingerprint),
        )
        .await
        .unwrap();
    let state = fixture.state();
    assert_eq!(
        state.execution_status(&report.execution_id).unwrap(),
        Some(ExecutionStatus::AgentSucceeded)
    );
    assert_eq!(state.reconciliation_event_count().unwrap(), 2);
    assert!(
        state
            .has_unresolved_workspace_execution(&report.workspace_id, &report.workspace_path)
            .unwrap()
    );

    let blocked = Fixture::new("");
    let report = blocked.run("cli-unknown").await.unwrap();
    assert!(
        blocked
            .reconcile(&report.execution_id, "cli-reconcile-active", None)
            .await
            .unwrap_err()
            .contains("active")
    );
    assert_eq!(blocked.state().reconciliation_event_count().unwrap(), 1);
    assert_eq!(
        blocked
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::Unknown)
    );
}

#[tokio::test]
async fn later_execution_creates_a_separate_session_without_reusing_execution_identity() {
    let fixture = Fixture::new("");
    let first = fixture.run("cli-completed").await.unwrap();
    let blocked = fixture.run("cli-completed").await.unwrap_err();
    assert!(blocked.contains("unresolved execution"));
    let request =
        codex_orchestrator::validation::request_from_state(&fixture.root, &first.execution_id)
            .unwrap();
    codex_orchestrator::validation::admit_validate_commit(
        &fixture.root,
        &request,
        codex_orchestrator::validation::Admission {
            admitted: true,
            reviewed_paths: vec![],
        },
    )
    .await
    .unwrap();
    let error = fixture.run("cli-completed").await.unwrap_err();
    assert!(error.contains("already validated"));
    let state = fixture.state();
    assert_eq!(state.count("runtime_sessions").unwrap(), 1);
    assert_eq!(state.count("provider_turns").unwrap(), 1);
}

#[tokio::test]
async fn another_task_cannot_take_over_an_unresolved_workspace() {
    let fixture = Fixture::new("");
    let original = std::fs::read_to_string(fixture.root.join("tasks/B1-0001.md")).unwrap();
    std::fs::write(
        fixture.root.join("tasks/B1-0002.md"),
        original.replace("B1-0001", "B1-0002"),
    )
    .unwrap();
    for args in [
        ["add", "tasks/B1-0002.md"].as_slice(),
        ["commit", "-m", "second task"].as_slice(),
    ] {
        let status = Command::new("git")
            .arg("-C")
            .arg(&fixture.root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let first = fixture.run("cli-completed").await.unwrap();
    assert_eq!(first.outcome, AgentOutcome::CompletedUnvalidated);
    let blocked = fixture
        .run_task("B1-0002", "cli-completed-change")
        .await
        .unwrap_err();
    assert!(blocked.contains("unresolved execution"));
    assert_eq!(fixture.state().count("executions").unwrap(), 1);
}

#[tokio::test]
async fn explicit_resume_and_continuation_keep_execution_lineage() {
    for (mode, resume) in [
        ("cli-recovery-resume", true),
        ("cli-recovery-unloaded", true),
        ("cli-recovery-continue", false),
    ] {
        let fixture = Fixture::new("");
        let first = fixture.run("cli-completed").await.unwrap();
        let view =
            codex_orchestrator::validation::inspect_candidate(&fixture.root, &first.execution_id)
                .unwrap();
        let digest = view["candidate_sha256"].as_str().unwrap();
        let _guard = RUNTIME_ENV.lock().await;
        unsafe { std::env::set_var("FAKE_APP_SERVER_MODE", mode) };
        let next = execution::recover_attempt(
            &fixture.root,
            &first.execution_id,
            PathBuf::from(env!("CARGO_BIN_EXE_fake_app_server")),
            digest,
            resume,
            None,
        )
        .await;
        unsafe { std::env::remove_var("FAKE_APP_SERVER_MODE") };
        let next = next.unwrap().unwrap();
        assert_eq!(next.execution_id, first.execution_id);
        assert_ne!(next.attempt_id, first.attempt_id);
        assert_ne!(next.provider_turn_id, first.provider_turn_id);
        assert_eq!(
            next.provider_session_id == first.provider_session_id,
            resume
        );
        assert_eq!(next.outcome, AgentOutcome::CompletedUnvalidated);
        assert_eq!(fixture.state().count("attempts").unwrap(), 2);
    }
}

#[tokio::test]
async fn abandon_requires_confirmed_terminal_history_and_releases_candidate_reservation() {
    let fixture = Fixture::new("");
    let first = fixture.run("cli-completed").await.unwrap();
    let view =
        codex_orchestrator::validation::inspect_candidate(&fixture.root, &first.execution_id)
            .unwrap();
    let digest = view["candidate_sha256"].as_str().unwrap();
    let _guard = RUNTIME_ENV.lock().await;
    unsafe { std::env::set_var("FAKE_APP_SERVER_MODE", "cli-reconcile-active") };
    let rejected = execution::recover_attempt(
        &fixture.root,
        &first.execution_id,
        PathBuf::from(env!("CARGO_BIN_EXE_fake_app_server")),
        digest,
        false,
        Some("reviewed and rejected"),
    )
    .await;
    unsafe { std::env::set_var("FAKE_APP_SERVER_MODE", "cli-reconcile-completed") };
    let accepted = execution::recover_attempt(
        &fixture.root,
        &first.execution_id,
        PathBuf::from(env!("CARGO_BIN_EXE_fake_app_server")),
        digest,
        false,
        Some("reviewed and rejected"),
    )
    .await;
    unsafe { std::env::remove_var("FAKE_APP_SERVER_MODE") };
    assert!(rejected.is_err());
    assert!(accepted.unwrap().is_none());
    assert_eq!(fixture.state().count("abandoned_executions").unwrap(), 1);
    assert!(
        !fixture
            .state()
            .has_unresolved_workspace_execution(&first.workspace_id, &first.workspace_path)
            .unwrap()
    );
    assert_eq!(
        fixture
            .state()
            .recovery_context(&first.execution_id)
            .unwrap()
            .unwrap()
            .status,
        "abandoned"
    );
}

#[test]
fn cli_live_progress_is_stderr_only_and_quiet_is_opt_in() {
    for quiet in [false, true] {
        let fixture = Fixture::new("");
        let mut command = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"));
        command
            .args(["next", "--root"])
            .arg(&fixture.root)
            .arg("--codex")
            .arg(env!("CARGO_BIN_EXE_fake_app_server"))
            .env("FAKE_APP_SERVER_MODE", "cli-progress");
        if quiet {
            command.arg("--quiet");
        }
        let output = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stderr}");
        assert!(stdout.contains("outcome: agent-completed/unvalidated"));
        assert!(!stdout.contains("fixture live message"));
        for expected in [
            "fixture live message",
            "fixture summary",
            "echo fixture",
            "fixture command output",
            "exit=0",
            "src/fixture.rs",
            "[usage]",
            "[limits]",
        ] {
            assert_eq!(stderr.contains(expected), !quiet, "{stderr}");
        }
        assert!(!stderr.contains("hidden reasoning fixture"));
    }
}

#[tokio::test]
async fn external_release_pin_blocks_wrong_artifact_before_model_start() {
    // The producer and consumer have independent Git roots and state stores.
    let producer = Fixture::new("");
    let consumer = Fixture::new("");
    let artifact = producer.root.join("release.txt");
    std::fs::write(&artifact, "v1").unwrap();
    let pin = Command::new("sha256sum").arg(&artifact).output().unwrap();
    assert!(pin.status.success());
    std::fs::write(consumer.root.join("release.sha256"), pin.stdout).unwrap();
    let task = consumer.root.join("tasks/B1-0001.md");
    let bytes = std::fs::read_to_string(&task).unwrap().replace(
        r#""preflight":[]"#,
        r#""preflight":[["sha256sum","--check","release.sha256"]]"#,
    );
    std::fs::write(task, bytes).unwrap();
    for args in [
        &["add", "release.sha256"][..],
        &["commit", "-am", "pin external release"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&consumer.root)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    std::fs::write(&artifact, "v2").unwrap();
    let err = consumer.run("cli-completed").await.unwrap_err();
    assert!(err.contains("preflight failed"), "{err}");
    assert_eq!(consumer.state().count("executions").unwrap(), 0);
    std::fs::write(&artifact, "v1").unwrap();
    assert_eq!(
        consumer.run("cli-completed").await.unwrap().outcome,
        AgentOutcome::CompletedUnvalidated
    );
}
