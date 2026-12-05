//! Explicit host admission, scoped commit, and independent validation evidence.

use crate::{
    execution::{AgentOutcome, RunReport},
    project::Project,
    state::{RepositoryState, ValidationRecord},
    workspace::GitRepository,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant},
};
use tokio::{process::Command as AsyncCommand, time::timeout};

const MAX_CAPTURE_BYTES: usize = 8192;

#[derive(Clone, Debug)]
pub struct Admission {
    /// Must be set by an explicit host flag after reviewing the candidate diff.
    pub admitted: bool,
    /// Exact repository-relative path set reviewed by the host.
    pub reviewed_paths: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ValidationRequest {
    pub task_id: String,
    pub execution_id: String,
    pub workspace_path: std::path::PathBuf,
    pub workspace_id: String,
    pub branch: String,
    pub initial_head: String,
    pub task_revision_id: String,
    pub spec_sha256: String,
    pub validation_policy_sha256: String,
    pub validation_commands: Vec<Vec<String>>,
    pub validation_timeout_seconds: u64,
    pub outcome: AgentOutcome,
}

impl From<&RunReport> for ValidationRequest {
    fn from(report: &RunReport) -> Self {
        Self {
            task_id: report.task_id.clone(),
            execution_id: report.execution_id.clone(),
            workspace_path: report.workspace_path.clone(),
            workspace_id: report.workspace_id.clone(),
            branch: report.branch.clone(),
            initial_head: report.initial_head.clone(),
            task_revision_id: report.task_revision_id.clone(),
            spec_sha256: report.spec_sha256.clone(),
            validation_policy_sha256: report.validation_policy_sha256.clone(),
            validation_commands: report.validation_commands.clone(),
            validation_timeout_seconds: report.validation_timeout_seconds,
            outcome: report.outcome.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationOutcome {
    Validated {
        evidence_id: String,
        commit_head: String,
    },
    NoChanges,
}

/// Reconstruct the admission payload after `agent run` has returned. This separates agent
/// execution from a later host diff review and validation command.
pub fn request_from_state(
    project_root: impl AsRef<Path>,
    execution_id: &str,
) -> Result<ValidationRequest, String> {
    let project_root = project_root
        .as_ref()
        .canonicalize()
        .map_err(|error| format!("resolve project root: {error}"))?;
    let state = RepositoryState::open(&project_root).map_err(|error| error.to_string())?;
    let context = state
        .validation_context(execution_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("execution {execution_id} was not found"))?;
    if context.status != "agent_succeeded" {
        return Err(format!(
            "execution outcome is {}; only agent_succeeded can be validated",
            context.status
        ));
    }
    if Path::new(&context.project_root)
        .canonicalize()
        .map_err(|error| error.to_string())?
        != project_root
    {
        return Err("execution belongs to a different project root".into());
    }
    let project = Project::load(&project_root)?;
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == context.task_id)
        .ok_or("task specification is no longer present")?;
    if task.sha256 != context.spec_sha256 {
        return Err("task specification changed since execution".into());
    }
    let effective = project.effective(task, None, None)?;
    let timeout_seconds = project.config.runtime.request_timeout_seconds;
    let saved_policy: serde_json::Value = serde_json::from_str(&context.policy_snapshot)
        .map_err(|error| format!("execution validation policy snapshot is invalid: {error}"))?;
    let saved_digest = saved_policy
        .get("validation_policy_sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or("execution is missing its validation policy digest")?;
    if saved_digest != policy_digest(&effective.validation, timeout_seconds)
        || saved_policy.get("validation_commands") != Some(&serde_json::json!(effective.validation))
        || saved_policy
            .get("validation_timeout_seconds")
            .and_then(serde_json::Value::as_u64)
            != Some(timeout_seconds)
    {
        return Err("effective validation policy changed since execution".into());
    }
    Ok(ValidationRequest {
        task_id: context.task_id,
        execution_id: context.execution_id,
        workspace_path: Path::new(&context.workspace_path).to_path_buf(),
        workspace_id: context.workspace_id,
        branch: context.branch,
        initial_head: context.initial_head,
        task_revision_id: context.task_revision_id,
        spec_sha256: task.sha256.clone(),
        validation_policy_sha256: policy_digest(&effective.validation, timeout_seconds),
        validation_commands: effective.validation,
        validation_timeout_seconds: timeout_seconds,
        outcome: AgentOutcome::CompletedUnvalidated,
    })
}

#[derive(Clone, Debug, Serialize)]
struct CommandEvidence {
    argv: Vec<String>,
    exit_code: Option<i32>,
    duration_ms: u128,
    stdout: String,
    stderr: String,
    error: Option<String>,
}

#[derive(Serialize)]
struct Evidence {
    schema_version: u32,
    workspace_id: String,
    task_id: String,
    task_revision_id: String,
    spec_sha256: String,
    validation_policy_sha256: String,
    candidate_head: String,
    commit_head: String,
    reviewed_paths: Vec<String>,
    candidate_commands: Vec<CommandEvidence>,
    committed_commands: Vec<CommandEvidence>,
    human_acceptance: Option<bool>,
}

fn git(path: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .map_err(|error| format!("spawn git {}: {error}", args.join(" ")))
}

fn git_text(path: &Path, args: &[&str]) -> Result<String, String> {
    let output = git(path, args)?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed ({}): {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|_| format!("git {} returned non-UTF-8 output", args.join(" ")))
}

fn changed_paths(root: &Path) -> Result<BTreeSet<String>, String> {
    let output = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
    )?;
    if !output.status.success() {
        return Err(format!(
            "git status failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let mut paths = BTreeSet::new();
    for record in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        if record.len() < 4 || record[2] != b' ' {
            return Err("unrecognized git status record; refusing ambiguous scope".into());
        }
        let path = std::str::from_utf8(&record[3..])
            .map_err(|_| "non-UTF-8 changed path; refusing ambiguous scope")?;
        paths.insert(path.to_owned());
    }
    Ok(paths)
}

fn policy_digest(commands: &[Vec<String>], timeout_seconds: u64) -> String {
    let canonical = serde_json::to_vec(&serde_json::json!({
        "argv": commands,
        "timeout_seconds": timeout_seconds,
    }))
    .expect("serializing validation policy is infallible");
    format!("{:x}", Sha256::digest(canonical))
}

fn check_snapshot(root: &Path, report: &ValidationRequest) -> Result<(), String> {
    let head = git_text(root, &["rev-parse", "HEAD"])?;
    if head != report.initial_head {
        return Err("workspace HEAD changed since the agent execution began".into());
    }
    let branch = git_text(root, &["branch", "--show-current"])?;
    if branch != report.branch {
        return Err("workspace branch changed since the agent execution began".into());
    }
    Ok(())
}

fn verify_spec_and_policy(project_root: &Path, report: &ValidationRequest) -> Result<(), String> {
    let project = Project::load(project_root)?;
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == report.task_id)
        .ok_or("selected task disappeared")?;
    if task.sha256 != report.spec_sha256 {
        return Err("task specification changed since execution".into());
    }
    let effective = project.effective(task, None, None)?;
    if effective.validation != report.validation_commands
        || project.config.runtime.request_timeout_seconds != report.validation_timeout_seconds
        || policy_digest(
            &effective.validation,
            project.config.runtime.request_timeout_seconds,
        ) != report.validation_policy_sha256
    {
        return Err("effective validation policy changed since execution".into());
    }
    let workspace_task = report.workspace_path.join(
        task.path
            .strip_prefix(&project.root)
            .map_err(|_| "task outside project")?,
    );
    let bytes =
        std::fs::read(workspace_task).map_err(|error| format!("read workspace task: {error}"))?;
    if format!("{:x}", Sha256::digest(&bytes)) != report.spec_sha256 {
        return Err("workspace task specification changed since execution".into());
    }
    Ok(())
}

async fn run_command(argv: &[String], cwd: &Path, deadline: Duration) -> CommandEvidence {
    let started = Instant::now();
    let result = if argv.is_empty() {
        Err("validation argv must not be empty".to_owned())
    } else {
        let mut command = AsyncCommand::new(&argv[0]);
        command.args(&argv[1..]).current_dir(cwd).kill_on_drop(true);
        match timeout(deadline, command.output()).await {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(error)) => Err(format!("validation command failed to start: {error}")),
            Err(_) => Err(format!(
                "validation command timed out after {} ms",
                deadline.as_millis()
            )),
        }
    };
    match result {
        Ok(output) => CommandEvidence {
            argv: argv.to_vec(),
            exit_code: output.status.code(),
            duration_ms: started.elapsed().as_millis(),
            stdout: bounded(&output.stdout),
            stderr: bounded(&output.stderr),
            error: (!output.status.success())
                .then(|| format!("command exited with {}", output.status)),
        },
        Err(error) => CommandEvidence {
            argv: argv.to_vec(),
            exit_code: None,
            duration_ms: started.elapsed().as_millis(),
            stdout: String::new(),
            stderr: String::new(),
            error: Some(error),
        },
    }
}

fn bounded(bytes: &[u8]) -> String {
    let end = bytes.len().min(MAX_CAPTURE_BYTES);
    format!(
        "{}{}",
        String::from_utf8_lossy(&bytes[..end]),
        if bytes.len() > end {
            "\n[output truncated]"
        } else {
            ""
        }
    )
}

async fn run_commands(
    commands: &[Vec<String>],
    cwd: &Path,
    deadline: Duration,
) -> Vec<CommandEvidence> {
    let mut results = Vec::new();
    for argv in commands {
        let result = run_command(argv, cwd, deadline).await;
        let failed = result.error.is_some();
        results.push(result);
        if failed {
            break;
        }
    }
    results
}

fn ensure_passed(results: &[CommandEvidence], phase: &str) -> Result<(), String> {
    if results.is_empty() || results.iter().any(|result| result.error.is_some()) {
        Err(format!("{phase} validation failed"))
    } else {
        Ok(())
    }
}

/// Admit the candidate only after explicit scope review, then validate, commit, and validate the
/// exact committed result. This function is called by the Rust host runner, never by the agent.
pub async fn admit_validate_commit(
    project_root: impl AsRef<Path>,
    report: &ValidationRequest,
    admission: Admission,
) -> Result<ValidationOutcome, String> {
    if report.outcome != AgentOutcome::CompletedUnvalidated {
        return Err(
            "only a confirmed agent-completed outcome can be admitted for validation".into(),
        );
    }
    if !admission.admitted {
        return Err("explicit validation admission is required".into());
    }
    let project_root = project_root
        .as_ref()
        .canonicalize()
        .map_err(|error| format!("resolve project root: {error}"))?;
    let repository = GitRepository::discover(&report.workspace_path)?;
    if repository.root
        != report
            .workspace_path
            .canonicalize()
            .map_err(|error| error.to_string())?
    {
        return Err("workspace identity no longer resolves to the recorded Git root".into());
    }
    let mut identity = Sha256::new();
    identity.update(repository.common_dir.as_os_str().as_encoded_bytes());
    identity.update([0]);
    identity.update(report.workspace_path.as_os_str().as_encoded_bytes());
    identity.update([0]);
    identity.update(report.branch.as_bytes());
    if format!("ws-{:x}", identity.finalize()) != report.workspace_id {
        return Err("workspace identity changed since execution".into());
    }
    let mut state = RepositoryState::open(&repository.root).map_err(|error| error.to_string())?;
    let _lock = state.try_lock().map_err(|error| error.to_string())?;
    check_snapshot(&repository.root, report)?;
    verify_spec_and_policy(&project_root, report)?;
    let changes = changed_paths(&repository.root)?;
    if changes.is_empty() {
        if !admission.reviewed_paths.is_empty() {
            return Err("scope review listed paths but the agent produced no changes".into());
        }
        return Ok(ValidationOutcome::NoChanges);
    }
    if admission.reviewed_paths.iter().any(|path| !safe_path(path)) {
        return Err("scope review contains an unsafe repository-relative path".into());
    }
    let reviewed: BTreeSet<_> = admission.reviewed_paths.iter().cloned().collect();
    if reviewed.len() != admission.reviewed_paths.len() || reviewed != changes {
        return Err(format!(
            "reviewed scope must exactly match changed paths; changed={changes:?}"
        ));
    }
    if reviewed
        .iter()
        .any(|path| path == ".git" || path.starts_with(".git/"))
    {
        return Err("Git metadata cannot be included in the reviewed scope".into());
    }
    let index = git(&repository.root, &["diff", "--cached", "--quiet"])?;
    if index.status.code() != Some(0) {
        return Err(
            "index contains changes; refusing to stage or commit ambiguous prior state".into(),
        );
    }
    let candidate = git_text(&repository.root, &["rev-parse", "HEAD"])?;
    let before_status = changes.clone();
    let deadline = Duration::from_secs(report.validation_timeout_seconds);
    let candidate_results =
        run_commands(&report.validation_commands, &repository.root, deadline).await;
    ensure_passed(&candidate_results, "candidate")?;
    check_snapshot(&repository.root, report)?;
    verify_spec_and_policy(&project_root, report)?;
    if changed_paths(&repository.root)? != before_status {
        return Err("candidate validation mutated unexpected workspace state".into());
    }

    let mut add_args = vec!["add".to_owned(), "--".to_owned()];
    add_args.extend(reviewed.iter().map(|path| format!(":(literal){path}")));
    let add_refs: Vec<_> = add_args.iter().map(String::as_str).collect();
    let added = git(&repository.root, &add_refs)?;
    if !added.status.success() {
        return Err(format!(
            "scoped git add failed: {}",
            String::from_utf8_lossy(&added.stderr)
        ));
    }
    let staged = git_text(&repository.root, &["diff", "--cached", "--name-only", "-z"])?;
    let staged_paths: BTreeSet<_> = staged
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    if staged_paths != reviewed {
        return Err(format!(
            "staged paths differ from reviewed scope: {staged_paths:?}"
        ));
    }
    check_snapshot(&repository.root, report)?;
    let committed = git(
        &repository.root,
        &[
            "commit",
            "-m",
            &format!("{}: validated task result", report.task_id),
        ],
    )?;
    if !committed.status.success() {
        return Err(format!(
            "host commit failed: {}",
            String::from_utf8_lossy(&committed.stderr)
        ));
    }
    let commit_head = git_text(&repository.root, &["rev-parse", "HEAD"])?;
    if commit_head == candidate {
        return Err("scoped commit did not advance HEAD".into());
    }
    if git_text(&repository.root, &["rev-parse", "HEAD^"])? != candidate {
        return Err("committed HEAD is not a direct child of the reviewed candidate".into());
    }
    if !changed_paths(&repository.root)?.is_empty() {
        return Err("workspace is not clean after scoped commit".into());
    }
    verify_spec_and_policy(&project_root, report)?;
    let committed_results =
        run_commands(&report.validation_commands, &repository.root, deadline).await;
    ensure_passed(&committed_results, "post-commit")?;
    if git_text(&repository.root, &["rev-parse", "HEAD"])? != commit_head
        || !changed_paths(&repository.root)?.is_empty()
    {
        return Err("post-commit validation changed HEAD or workspace state".into());
    }
    check_snapshot_after_commit(&repository.root, &report.branch, &commit_head)?;
    verify_spec_and_policy(&project_root, report)?;

    let evidence = Evidence {
        schema_version: 1,
        workspace_id: report.workspace_id.clone(),
        task_id: report.task_id.clone(),
        task_revision_id: report.task_revision_id.clone(),
        spec_sha256: report.spec_sha256.clone(),
        validation_policy_sha256: report.validation_policy_sha256.clone(),
        candidate_head: candidate,
        commit_head: commit_head.clone(),
        reviewed_paths: reviewed.into_iter().collect(),
        candidate_commands: candidate_results,
        committed_commands: committed_results,
        human_acceptance: None,
    };
    let evidence_bytes = serde_json::to_vec(&evidence).map_err(|error| error.to_string())?;
    let evidence_id = format!("validation-{}", report.execution_id);
    state
        .record_validation(ValidationRecord {
            id: &evidence_id,
            execution_id: &report.execution_id,
            task_revision_id: &report.task_revision_id,
            policy_revision: &report.validation_policy_sha256,
            code_head: &commit_head,
            command: "host-commit-and-independent-validation",
            exit_code: Some(0),
            evidence: &evidence_bytes,
        })
        .map_err(|error| error.to_string())?;
    Ok(ValidationOutcome::Validated {
        evidence_id,
        commit_head,
    })
}

fn check_snapshot_after_commit(root: &Path, branch: &str, head: &str) -> Result<(), String> {
    if git_text(root, &["branch", "--show-current"])? != branch {
        return Err("workspace branch changed during validation".into());
    }
    if git_text(root, &["rev-parse", "HEAD"])? != head {
        return Err("workspace HEAD changed during validation".into());
    }
    Ok(())
}

fn safe_path(value: &str) -> bool {
    let path = Path::new(value);
    !value.is_empty()
        && !path.is_absolute()
        && !value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && !value.starts_with(':')
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}
