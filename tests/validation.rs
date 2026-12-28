use codex_orchestrator::{
    execution::{self, AgentOutcome, RunOptions},
    state::{ExecutionStatus, RepositoryState},
    validation::{self, Admission, ValidationOutcome},
};
use rusqlite::Connection;
use std::{
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
static RUNTIME_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    root: PathBuf,
    common: PathBuf,
}

impl Fixture {
    fn new(project_validation: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "b1-validation-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            id
        ));
        std::fs::create_dir_all(root.join("tasks")).unwrap();
        std::fs::write(root.join("AGENTS.md"), "Fixture instructions.\n").unwrap();
        let project_validation = if project_validation.is_empty() {
            "[]".to_owned()
        } else {
            project_validation.to_owned()
        };
        std::fs::write(
            root.join("orchestrator.toml"),
            format!(
                "schema_version = 1\ntasks_dir = \"tasks\"\nbase_branch = \"main\"\nremote = \"origin\"\n[workspace]\nstrategy = \"existing-checkout\"\n[defaults]\nmodel = \"fixture-model\"\neffort = \"medium\"\n[policy]\nnetwork = false\napproval_mode = \"never\"\n[commands]\npreflight = []\nvalidation = {project_validation}\n[runtime]\nstartup_timeout_seconds = 5\nrequest_timeout_seconds = 5\nshutdown_timeout_seconds = 2\n"
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("tasks/B1-0005.md"),
            "---\n{\"id\":\"B1-0005\",\"codex\":{},\"depends_on\":[],\"preflight\":[],\"validation\":[[\"/bin/true\"]]}\n---\nFixture task body.\n",
        )
        .unwrap();
        let git = |args: &[&str]| {
            let result = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Fixture"]);
        git(&["config", "user.email", "fixture@example.invalid"]);
        git(&["add", "AGENTS.md", "orchestrator.toml", "tasks/B1-0005.md"]);
        git(&["commit", "-m", "fixture"]);
        let common = root.join(".git");
        Self { root, common }
    }

    async fn run(&self, mode: &str) -> Result<execution::RunReport, String> {
        let _guard = RUNTIME_ENV.lock().await;
        unsafe { std::env::set_var("FAKE_APP_SERVER_MODE", mode) };
        let result = execution::run(RunOptions {
            project_root: self.root.clone(),
            task_id: "B1-0005".into(),
            codex_executable: PathBuf::from(env!("CARGO_BIN_EXE_fake_app_server")),
            interactive: false,
            model_override: None,
            effort_override: None,
        })
        .await;
        unsafe { std::env::remove_var("FAKE_APP_SERVER_MODE") };
        result
    }

    fn change(&self) {
        std::fs::create_dir_all(self.root.join("src")).unwrap();
        std::fs::write(self.root.join("src/generated.rs"), "pub fn fixture() {}\n").unwrap();
    }

    fn git(&self, args: &[&str]) {
        let result = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn state(&self) -> RepositoryState {
        RepositoryState::open_common_dir(&self.common).unwrap()
    }

    async fn admit_async(
        &self,
        report: &execution::RunReport,
        paths: &[&str],
    ) -> Result<ValidationOutcome, String> {
        let request = validation::request_from_state(&self.root, &report.execution_id)?;
        validation::admit_validate_commit(
            &self.root,
            &request,
            Admission {
                admitted: true,
                reviewed_paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            },
        )
        .await
    }

    fn evidence(&self, id: &str) -> (String, Vec<u8>) {
        let db =
            Connection::open(self.common.join("orchestrator-task-state/runtime.sqlite3")).unwrap();
        db.query_row(
            "SELECT code_head, evidence FROM validation_evidence WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn explicit_scope_commit_and_exact_head_evidence_complete_the_fake_runtime_flow() {
    let fixture = Fixture::new("[]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert_eq!(report.outcome, AgentOutcome::CompletedUnvalidated);
    let outcome = fixture
        .admit_async(&report, &["src/generated.rs"])
        .await
        .unwrap();
    let ValidationOutcome::Validated {
        evidence_id,
        commit_head,
    } = outcome;
    assert_eq!(
        fixture
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::Validated)
    );
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 1);
    let (stored_head, bytes) = fixture.evidence(&evidence_id);
    assert_eq!(stored_head, commit_head);
    let evidence: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(evidence["commit_head"], commit_head);
    assert_eq!(evidence["candidate_head"], report.initial_head);
    assert_eq!(evidence["human_acceptance"], serde_json::Value::Null);
    assert!(fixture.git_status_clean());
}

#[tokio::test]
async fn scope_must_match_exact_changes_and_validation_failure_never_commits() {
    let fixture = Fixture::new("[[\"/bin/false\"]]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/other.rs"])
            .await
            .unwrap_err()
            .contains("reviewed scope")
    );
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("candidate validation failed")
    );
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
    assert_eq!(fixture.head(), report.initial_head);
}

#[tokio::test]
async fn failed_candidate_validation_can_be_explicitly_retried_without_losing_failure_evidence() {
    let fixture = Fixture::new("[[\"bash\",\"-c\",\"test -f .git/info/recovery-pass\"]]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .is_err()
    );
    assert_eq!(fixture.state().count("validation_failures").unwrap(), 1);
    assert_eq!(
        fixture
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::ValidationFailed)
    );
    std::fs::write(
        fixture.root.join(".git/info/recovery-pass"),
        "allow retry\\n",
    )
    .unwrap();
    let outcome = fixture
        .admit_async(&report, &["src/generated.rs"])
        .await
        .unwrap();
    assert!(matches!(outcome, ValidationOutcome::Validated { .. }));
    assert_eq!(fixture.state().count("validation_failures").unwrap(), 1);
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 1);
    assert_eq!(
        fixture
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::Validated)
    );
}

#[tokio::test]
async fn failed_post_commit_validation_leaves_commit_without_verified_evidence() {
    let fixture =
        Fixture::new("[[\"bash\",\"-c\",\"test \\\"$(git log -1 --format=%s)\\\" = fixture\"]]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("post-commit validation failed")
    );
    assert_ne!(fixture.head(), report.initial_head);
    assert!(fixture.git_status_clean());
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
}

#[tokio::test]
async fn candidate_validation_that_mutates_unreviewed_state_is_rejected() {
    let fixture = Fixture::new("[[\"bash\",\"-c\",\"printf generated > surprise.txt\"]]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("mutated reviewed")
    );
    assert_eq!(fixture.head(), report.initial_head);
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
}

#[tokio::test]
async fn dirty_workspace_unexpected_head_and_modified_spec_or_policy_are_refused() {
    let dirty = Fixture::new("[]");
    dirty.change();
    assert!(dirty.run("cli-completed").await.is_err());

    let moved = Fixture::new("[]");
    let report = moved.run("cli-completed-change").await.unwrap();
    moved.git(&["commit", "--allow-empty", "-m", "unexpected"]);
    assert!(
        moved
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("HEAD changed")
    );

    let spec = Fixture::new("[]");
    let report = spec.run("cli-completed-change").await.unwrap();
    std::fs::write(
        spec.root.join("tasks/B1-0005.md"),
        "changed specification\n",
    )
    .unwrap();
    assert!(
        spec.admit_async(&report, &["src/generated.rs"])
            .await
            .is_err()
    );

    let policy = Fixture::new("[]");
    let report = policy.run("cli-completed-change").await.unwrap();
    let config = std::fs::read_to_string(policy.root.join("orchestrator.toml")).unwrap();
    std::fs::write(
        policy.root.join("orchestrator.toml"),
        config.replace("validation = []", "validation = [[\"/bin/false\"]]"),
    )
    .unwrap();
    assert!(
        policy
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("policy changed")
    );
}

#[tokio::test]
async fn no_change_is_explicit_and_unvalidated_or_unknown_outcomes_cannot_be_admitted() {
    let no_change = Fixture::new("[]");
    let report = no_change.run("cli-completed").await.unwrap();
    let outcome = no_change.admit_async(&report, &[]).await.unwrap();
    assert!(
        matches!(outcome, ValidationOutcome::Validated { commit_head, .. }
        if commit_head == report.initial_head)
    );
    assert_eq!(no_change.state().count("validation_evidence").unwrap(), 1);
    assert_eq!(no_change.head(), report.initial_head);

    let unknown = Fixture::new("[]");
    let report = unknown.run("cli-unknown").await.unwrap();
    assert!(matches!(report.outcome, AgentOutcome::Unknown(_)));
    unknown.change();
    assert!(
        unknown
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("agent_succeeded")
    );
    assert_eq!(unknown.state().count("validation_evidence").unwrap(), 0);

    let failed = Fixture::new("[]");
    let report = failed.run("cli-failed").await.unwrap();
    assert!(matches!(report.outcome, AgentOutcome::Failed(_)));
    failed.change();
    assert!(
        failed
            .admit_async(&report, &["src/generated.rs"])
            .await
            .is_err()
    );
    assert_eq!(failed.state().count("validation_evidence").unwrap(), 0);
}

impl Fixture {
    fn head(&self) -> String {
        String::from_utf8(
            Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned()
    }
    fn git_status_clean(&self) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["status", "--porcelain"])
            .output()
            .unwrap()
            .stdout
            .is_empty()
    }
}

#[tokio::test]
async fn candidate_bytes_are_bound_to_the_execution_before_host_admission() {
    let fixture = Fixture::new("[]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    std::fs::write(fixture.root.join("src/generated.rs"), "different bytes\n").unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("candidate contents changed")
    );
    assert_eq!(fixture.head(), report.initial_head);
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
}

#[tokio::test]
async fn validation_cannot_rewrite_an_already_reviewed_path() {
    let fixture = Fixture::new("[[\"bash\",\"-c\",\"printf changed > src/generated.rs\"]]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("mutated reviewed")
    );
    assert_eq!(fixture.head(), report.initial_head);
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
    assert_eq!(fixture.state().count("validation_failures").unwrap(), 1);
    assert_eq!(
        fixture
            .state()
            .execution_status(&report.execution_id)
            .unwrap(),
        Some(ExecutionStatus::ValidationFailed)
    );
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn local_validator_script_change_invalidates_policy() {
    let fixture = Fixture::new("[[\"bash\",\"validate.sh\"]]");
    std::fs::write(fixture.root.join("validate.sh"), "exit 0\n").unwrap();
    fixture.git(&["add", "validate.sh"]);
    fixture.git(&["commit", "-m", "validator"]);
    let report = fixture.run("cli-completed-change").await.unwrap();
    std::fs::write(fixture.root.join("validate.sh"), "exit 1\n").unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs", "validate.sh"])
            .await
            .unwrap_err()
            .contains("policy changed")
    );
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn commit_hook_cannot_add_unreviewed_content_to_verified_commit() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("[]");
    let report = fixture.run("cli-completed-change").await.unwrap();
    let hooks = fixture.common.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    fixture.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let hook = hooks.join("pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\nprintf injected > injected.txt\ngit add injected.txt\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("actual commit differs")
    );
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 0);
    assert_eq!(fixture.state().count("validation_failures").unwrap(), 1);
}

#[tokio::test]
async fn previously_reconstructed_request_cannot_be_admitted_twice() {
    let fixture = Fixture::new("[]");
    let report = fixture.run("cli-completed").await.unwrap();
    let request = validation::request_from_state(&fixture.root, &report.execution_id).unwrap();
    let admission = Admission {
        admitted: true,
        reviewed_paths: vec![],
    };
    validation::admit_validate_commit(&fixture.root, &request, admission.clone())
        .await
        .unwrap();
    assert!(
        validation::admit_validate_commit(&fixture.root, &request, admission)
            .await
            .unwrap_err()
            .contains("only agent_succeeded")
    );
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 1);
}

#[tokio::test]
async fn explicit_post_commit_retry_checks_durable_tree_and_keeps_failures() {
    let fixture = Fixture::new(
        "[[\"bash\",\"-c\",\"test \\\"$(git log -1 --format=%s)\\\" = fixture || test -f .git/info/recovery-pass\"]]",
    );
    let report = fixture.run("cli-completed-change").await.unwrap();
    assert!(
        fixture
            .admit_async(&report, &["src/generated.rs"])
            .await
            .unwrap_err()
            .contains("post-commit validation failed")
    );
    let head = fixture.head();
    assert_ne!(head, report.initial_head);
    assert!(
        validation::retry_committed(&fixture.root, &report.execution_id, &report.initial_head)
            .await
            .is_err()
    );
    assert!(
        validation::retry_committed(&fixture.root, &report.execution_id, &head)
            .await
            .is_err()
    );
    std::fs::write(fixture.root.join(".git/info/recovery-pass"), "allow retry").unwrap();
    let outcome = validation::retry_committed(&fixture.root, &report.execution_id, &head)
        .await
        .unwrap();
    assert!(matches!(outcome,ValidationOutcome::Validated{commit_head,..} if commit_head==head));
    assert_eq!(
        fixture.state().count("validation_failure_history").unwrap(),
        2
    );
    assert_eq!(fixture.state().count("validation_evidence").unwrap(), 1);
}

#[tokio::test]
async fn named_acceptance_check_blocks_commit_even_when_standard_checks_pass() {
    let f = Fixture::new("[]");
    let spec = f.root.join("tasks/B1-0005.md");
    let contents = std::fs::read_to_string(&spec).unwrap().replacen(
        '{',
        r#"{"acceptance":[{"criterion":"reject invalid input","command":["/bin/false"]}],"#,
        1,
    );
    std::fs::write(&spec, contents).unwrap();
    f.git(&["commit", "-am", "declare acceptance"]);
    let report = f.run("cli-completed-change").await.unwrap();
    let err = f
        .admit_async(&report, &["src/generated.rs"])
        .await
        .unwrap_err();
    assert!(err.contains("validation failed"), "{err}");
    assert_eq!(f.head(), report.initial_head);
    assert_eq!(f.state().count("validation_evidence").unwrap(), 0);
}

#[tokio::test]
async fn changing_declared_indirect_input_invalidates_review() {
    let f = Fixture::new("[]");
    let path = f.root.join("orchestrator.toml");
    let contents = std::fs::read_to_string(&path).unwrap().replace(
        "[commands]",
        "[commands]\nvalidation_inputs = [\"oracle.txt\"]",
    );
    std::fs::write(path, contents).unwrap();
    let oracle = f.root.join("oracle.txt");
    std::fs::write(&oracle, "original").unwrap();
    f.git(&["add", "oracle.txt"]);
    f.git(&["commit", "-am", "pin oracle"]);
    let report = f.run("cli-completed-change").await.unwrap();
    std::fs::write(&oracle, "modified").unwrap();
    let err = f
        .admit_async(&report, &["src/generated.rs", "oracle.txt"])
        .await
        .unwrap_err();
    assert!(err.contains("policy changed"), "{err}");
    assert_eq!(f.head(), report.initial_head);
}

#[tokio::test]
async fn zero_exit_wrong_answer_and_modified_oracle_fail_independently() {
    use sha2::{Digest, Sha256};
    for (expected, mutate) in [("42", false), ("41", true), ("41", false)] {
        let f = Fixture::new("[]");
        let spec = f.root.join("tasks/B1-0005.md");
        let oracle = f.root.join("fixture.txt");
        std::fs::write(&oracle, "41").unwrap();
        let check = serde_json::json!({"criterion":"amount in minor units","command":["/bin/cat","fixture.txt"],"expected_stdout":expected,"oracles":{"fixture.txt":format!("{:x}",Sha256::digest("41"))}});
        let contents = std::fs::read_to_string(&spec).unwrap().replacen(
            '{',
            &format!("{{\"acceptance\":[{check}],"),
            1,
        );
        std::fs::write(&spec, contents).unwrap();
        f.git(&["add", "fixture.txt"]);
        f.git(&["commit", "-am", "pin expected result"]);
        let report = f.run("cli-completed-change").await.unwrap();
        if mutate {
            std::fs::write(oracle, "42").unwrap();
        }
        let result = f.admit_async(&report, &["src/generated.rs"]).await;
        if expected == "42" || mutate {
            assert!(result.is_err());
            assert_eq!(f.head(), report.initial_head);
        } else {
            result.unwrap();
        }
    }
}
