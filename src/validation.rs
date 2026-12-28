//! Explicit host admission, scoped commit, and independent validation evidence.

use crate::{
    execution::AgentOutcome,
    project::Project,
    state::{RepositoryState, ValidationRecord},
    workspace::GitRepository,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Admission {
    /// Must be set by an explicit host flag after reviewing the candidate diff.
    pub admitted: bool,
    /// Exact repository-relative path set reviewed by the host.
    pub reviewed_paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationRequest {
    pub task_id: String,
    pub execution_id: String,
    pub workspace_path: std::path::PathBuf,
    pub workspace_id: String,
    pub branch: String,
    pub initial_head: String,
    pub task_revision_id: String,
    pub spec_sha256: String,
    pub candidate_sha256: String,
    pub validation_policy_sha256: String,
    pub validation_commands: Vec<Vec<String>>,
    pub acceptance: Vec<crate::project::AcceptanceCheck>,
    pub validation_timeout_seconds: u64,
    pub outcome: AgentOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationOutcome {
    Validated {
        evidence_id: String,
        commit_head: String,
    },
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
    crate::project::ProjectConfig::require_single_repository(&project_root)?;
    let _lock =
        RepositoryState::lock_repository(&project_root).map_err(|error| error.to_string())?;
    let state = RepositoryState::open(&project_root).map_err(|error| error.to_string())?;
    request_from_locked_state(&project_root, execution_id, &state)
}

pub(crate) fn request_from_locked_state(
    project_root: &Path,
    execution_id: &str,
    state: &RepositoryState,
) -> Result<ValidationRequest, String> {
    let context = state
        .validation_context(execution_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("execution {execution_id} was not found"))?;
    if !matches!(
        context.status.as_str(),
        "agent_succeeded" | "validation_failed"
    ) {
        return Err(format!(
            "execution outcome is {}; only agent_succeeded or validation_failed can be validated",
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
    let project = Project::load(project_root)?;
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == context.task_id)
        .ok_or("task specification is no longer present")?;
    if task.sha256 != context.spec_sha256 {
        return Err("task specification changed since execution".into());
    }
    let effective = project.effective(task, None, None)?;
    let timeout_seconds = project.config.runtime.command_timeout_seconds;
    let saved_policy: serde_json::Value = serde_json::from_str(&context.policy_snapshot)
        .map_err(|error| format!("execution validation policy snapshot is invalid: {error}"))?;
    let saved_digest = saved_policy
        .get("validation_policy_sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or("execution is missing its validation policy digest")?;
    let digest = policy_digest(project_root, &effective.validation, timeout_seconds)?;
    if saved_digest != digest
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
        candidate_sha256: saved_policy
            .get("candidate_sha256")
            .and_then(serde_json::Value::as_str)
            .ok_or("execution has no bound candidate; explicit reconciliation required")?
            .to_owned(),
        validation_policy_sha256: digest,
        validation_commands: effective.validation,
        acceptance: task.metadata.acceptance.clone(),
        validation_timeout_seconds: timeout_seconds,
        outcome: AgentOutcome::CompletedUnvalidated,
    })
}

#[derive(Clone, Debug, Serialize)]
struct CommandEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    criterion: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_matches: Option<bool>,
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
    candidate_sha256: String,
    commit_head: String,
    commit_tree: String,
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

pub(crate) fn changed_paths(root: &Path) -> Result<BTreeSet<String>, String> {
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

/// Hash actual candidate bytes, executable mode and symlink targets, not merely path names.
/// Git-visible changes only; ignored files and external dependencies are outside this contract.
fn fingerprint_path(root: &Path, relative: &str) -> Result<String, String> {
    if !safe_path(relative) {
        return Err(format!("unsafe candidate path: {relative:?}"));
    }
    let path = root.join(relative);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok("deleted".into());
        }
        Err(error) => return Err(format!("stat {relative}: {error}")),
    };
    let parent = path.parent().ok_or("missing candidate parent")?;
    if !parent
        .canonicalize()
        .map_err(|error| error.to_string())?
        .starts_with(root)
    {
        return Err(format!("candidate path escapes workspace: {relative:?}"));
    }
    let mut digest = Sha256::new();
    if metadata.file_type().is_symlink() {
        digest.update(b"symlink\0");
        let target = fs::read_link(path).map_err(|error| error.to_string())?;
        digest.update(target.as_os_str().as_encoded_bytes());
    } else if metadata.is_file() {
        digest.update(b"file\0");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            digest.update((metadata.permissions().mode() & 0o111).to_be_bytes());
        }
        let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
        let mut buffer = [0_u8; 8192];
        loop {
            let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
    } else {
        return Err(format!(
            "unsupported candidate entry (directory/submodule/special file): {relative:?}"
        ));
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub(crate) fn candidate_digest(root: &Path) -> Result<String, String> {
    let mut entries = BTreeMap::new();
    for path in changed_paths(root)? {
        entries.insert(path.clone(), fingerprint_path(root, &path)?);
    }
    let encoded = serde_json::to_vec(&entries).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

pub(crate) fn require_unstaged(root: &Path) -> Result<(), String> {
    let index = git(root, &["diff", "--cached", "--quiet"])?;
    if index.status.code() != Some(0) {
        return Err("index contains changes; refusing ambiguous staged state".into());
    }
    Ok(())
}

/// Bind the command contract plus config, explicit inputs and directly referenced local files.
/// This is not a hermetic dependency closure: shell expressions, PATH executables and
/// transitive inputs are trusted project policy, not inferred dependencies.
pub(crate) fn policy_digest(
    root: &Path,
    commands: &[Vec<String>],
    timeout_seconds: u64,
) -> Result<String, String> {
    let mut files = BTreeMap::new();
    let config = root.join("orchestrator.toml");
    if !fs::symlink_metadata(&config)
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("orchestrator.toml must be a regular repository file".into());
    }
    files.insert(
        "orchestrator.toml".to_owned(),
        fingerprint_path(root, "orchestrator.toml")?,
    );
    // Include reviewed transitive inputs in the existing file map. An empty
    // declaration preserves the digest of every pre-existing policy.
    let config = crate::project::ProjectConfig::parse(
        &fs::read_to_string(config).map_err(|e| e.to_string())?,
    )?;
    for relative in config.commands.validation_inputs {
        let path = root.join(&relative);
        if !path.is_file() || path.canonicalize().map_err(|e| e.to_string())? != path {
            return Err(format!(
                "validation input {relative:?} must be a regular file without symlinks"
            ));
        }
        files.insert(relative.clone(), fingerprint_path(root, &relative)?);
    }
    for argument in commands.iter().flatten() {
        let path = Path::new(argument);
        let path = if path.is_absolute() {
            match path.strip_prefix(root) {
                Ok(relative) => relative,
                Err(_) => continue,
            }
        } else {
            path.strip_prefix(".").unwrap_or(path)
        };
        let Some(relative) = path.to_str() else {
            continue;
        };
        if !safe_path(relative) {
            continue;
        }
        let full = root.join(path);
        match fs::symlink_metadata(&full) {
            Ok(metadata) if metadata.is_file() => {
                files.insert(relative.to_owned(), fingerprint_path(root, relative)?);
            }
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "validation input {relative:?} is a symlink; explicit regular file required"
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("stat validation input {relative}: {error}")),
        }
    }
    let canonical = serde_json::to_vec(&serde_json::json!({
        "argv": commands,
        "timeout_seconds": timeout_seconds,
        "local_files": files,
    }))
    .map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(canonical)))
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
    task.metadata.verify_oracles(&report.workspace_path)?;
    if effective.validation != report.validation_commands
        || project.config.runtime.command_timeout_seconds != report.validation_timeout_seconds
        || policy_digest(
            project_root,
            &effective.validation,
            project.config.runtime.command_timeout_seconds,
        )? != report.validation_policy_sha256
        || policy_digest(
            &report.workspace_path,
            &effective.validation,
            report.validation_timeout_seconds,
        )? != report.validation_policy_sha256
    {
        return Err("effective validation policy changed since execution".into());
    }
    let workspace_task = report.workspace_path.join(
        task.path
            .strip_prefix(&project.root)
            .map_err(|_| "task outside project")?,
    );
    let workspace_task = workspace_task
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !workspace_task.starts_with(&report.workspace_path) {
        return Err("workspace task specification escaped the workspace".into());
    }
    let bytes =
        std::fs::read(workspace_task).map_err(|error| format!("read workspace task: {error}"))?;
    if format!("{:x}", Sha256::digest(&bytes)) != report.spec_sha256 {
        return Err("workspace task specification changed since execution".into());
    }
    Ok(())
}

async fn run_command(argv: &[String], cwd: &Path, deadline: Duration) -> CommandEvidence {
    let result = crate::preflight::run_command(argv, cwd, deadline).await;
    CommandEvidence {
        criterion: None,
        output_matches: None,
        argv: result.argv,
        exit_code: result.status,
        duration_ms: result.duration.as_millis(),
        stdout: result.stdout,
        stderr: result.stderr,
        error: result.error,
    }
}

async fn run_commands(
    report: &ValidationRequest,
    cwd: &Path,
    deadline: Duration,
) -> Vec<CommandEvidence> {
    let mut results = Vec::new();
    let commands = &report.validation_commands;
    let offset = commands.len() - report.acceptance.len();
    for (i, argv) in commands.iter().enumerate() {
        let mut result = run_command(argv, cwd, deadline).await;
        if let Err(e) = verify_spec_and_policy(cwd, report) {
            result.error = Some(e);
        }
        if i >= offset {
            let check = &report.acceptance[i - offset];
            result.criterion = Some(check.criterion.clone());
            if let Some(expected) = &check.expected_stdout {
                let matches = result.stdout == *expected;
                result.output_matches = Some(matches);
                if !matches && result.error.is_none() {
                    result.error = Some(format!("unexpected stdout for {}", check.criterion));
                }
            }
        }
        let failed = result.error.is_some();
        results.push(result);
        if failed {
            break;
        }
    }
    results
}

fn log_command_phase(
    state: &mut RepositoryState,
    execution_id: &str,
    phase: &str,
    commands: &[CommandEvidence],
) {
    for command in commands {
        let detail=serde_json::json!({"argv":command.argv,"exit_code":command.exit_code,"duration_ms":command.duration_ms,"stdout":command.stdout,"stderr":command.stderr,"error":command.error,"capture":"bounded; truncation status unavailable"}).to_string();
        let outcome = if command.exit_code == Some(0) && command.error.is_none() {
            "passed"
        } else {
            "failed"
        };
        let _ = state.record_event(execution_id, phase, outcome, Some(&detail));
    }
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
    // Resolve the authoritative execution and re-read it under the same lock used
    // by execution. Caller-supplied requests are not trusted as evidence.
    crate::project::ProjectConfig::require_single_repository(&project_root)?;
    let _lock =
        RepositoryState::lock_repository(&project_root).map_err(|error| error.to_string())?;
    validate_locked(project_root, report, admission, &_lock).await
}
pub(crate) async fn validate_locked(
    project_root: std::path::PathBuf,
    report: &ValidationRequest,
    admission: Admission,
    _guard: &crate::state::RepositoryLock,
) -> Result<ValidationOutcome, String> {
    if !admission.admitted || report.outcome != AgentOutcome::CompletedUnvalidated {
        return Err("explicit admission of a completed candidate required".into());
    }
    let mut state = RepositoryState::open(&project_root).map_err(|error| error.to_string())?;
    let authoritative = request_from_locked_state(&project_root, &report.execution_id, &state)?;
    if &authoritative != report {
        return Err("stale or modified validation request".into());
    }
    let report = &authoritative;
    let repository = GitRepository::discover(&report.workspace_path)?;
    if repository.common_dir != state.paths().common_dir {
        return Err("execution workspace belongs to a different Git repository".into());
    }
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
    check_snapshot(&repository.root, report)?;
    verify_spec_and_policy(&project_root, report)?;
    let changes = changed_paths(&repository.root)?;
    if admission.reviewed_paths.iter().any(|path| !safe_path(path)) {
        return Err("scope review contains an unsafe repository-relative path".into());
    }
    let reviewed: BTreeSet<_> = admission.reviewed_paths.iter().cloned().collect();
    if reviewed.len() != admission.reviewed_paths.len() || reviewed != changes {
        return Err(format!(
            "reviewed scope must exactly match changed paths; changed={changes:?}"
        ));
    }
    require_unstaged(&repository.root)?;
    if candidate_digest(&repository.root)? != report.candidate_sha256 {
        return Err(
            "candidate contents changed since agent completion; reconciliation required".into(),
        );
    }

    let candidate = git_text(&repository.root, &["rev-parse", "HEAD"])?;
    let deadline = Duration::from_secs(report.validation_timeout_seconds);
    let mut candidate_results = Vec::new();
    let mut committed_results = Vec::new();
    let mut phase = "candidate";
    let result = async {
        candidate_results =
            run_commands(report, &repository.root, deadline).await;
        log_command_phase(
            &mut state,
            &report.execution_id,
            "candidate_validation",
            &candidate_results,
        );
        ensure_passed(&candidate_results, "candidate")?;
        check_snapshot(&repository.root, report)?;
        verify_spec_and_policy(&project_root, report)?;
        require_unstaged(&repository.root)?;
        if candidate_digest(&repository.root)? != report.candidate_sha256 {
            return Err("candidate validation mutated reviewed workspace contents".into());
        }

        phase = "commit";
        let commit_head = if reviewed.is_empty() {
            // Explicit no-change case: validate the existing exact HEAD without an empty commit.
            candidate.clone()
        } else {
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
            let staged = git(
                &repository.root,
                &["diff", "--cached", "--name-only", "-z", "--no-renames"],
            )?;
            if !staged.status.success() {
                return Err("cannot inspect staged scope".into());
            }
            let staged_paths: BTreeSet<_> = std::str::from_utf8(&staged.stdout)
                .map_err(|_| "non-UTF-8 staged paths")?
                .split('\0')
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
                .collect();
            if staged_paths != reviewed
                || candidate_digest(&repository.root)? != report.candidate_sha256
            {
                return Err("staged candidate differs from the reviewed scope or contents".into());
            }
            check_snapshot(&repository.root, report)?;
            verify_spec_and_policy(&project_root, report)?;
            let tree = git_text(&repository.root, &["write-tree"])?;
            let attempt_id=state.recovery_context(&report.execution_id).map_err(|e|e.to_string())?.ok_or("missing execution attempt")?.attempt_id;
            let intent=serde_json::json!({"attempt_id":attempt_id,"candidate_sha256":report.candidate_sha256,"reviewed_paths":reviewed,"candidate_commands":candidate_results,"spec_sha256":report.spec_sha256,"validation_policy_sha256":report.validation_policy_sha256}).to_string();
            state.connection().execute("INSERT INTO commit_intents(execution_id,parent,tree,evidence) VALUES (?1,?2,?3,?4) ON CONFLICT(execution_id) DO UPDATE SET parent=excluded.parent,tree=excluded.tree,evidence=excluded.evidence",rusqlite::params![report.execution_id,candidate,tree,intent]).map_err(|e|e.to_string())?;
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
            let head = git_text(&repository.root, &["rev-parse", "HEAD"])?;
            let parents = git_text(
                &repository.root,
                &["rev-list", "--parents", "-n", "1", "HEAD"],
            )?;
            if head == candidate
                || parents != format!("{head} {candidate}")
                || git_text(&repository.root, &["rev-parse", "HEAD^{tree}"])? != tree
            {
                return Err("actual commit differs from the reviewed staged tree or parent".into());
            }
            head
        };
        if !changed_paths(&repository.root)?.is_empty() {
            return Err("workspace is not clean after scoped commit".into());
        }
        verify_candidate_identity(&repository.root, &report.branch, &commit_head)?;
        verify_spec_and_policy(&project_root, report)?;
        let commit_tree = git_text(&repository.root, &["rev-parse", "HEAD^{tree}"])?;
        phase = "post-commit";
        committed_results =
            run_commands(report, &repository.root, deadline).await;
        log_command_phase(
            &mut state,
            &report.execution_id,
            "committed_validation",
            &committed_results,
        );
        ensure_passed(&committed_results, "post-commit")?;
        if !changed_paths(&repository.root)?.is_empty() {
            return Err("post-commit validation changed workspace state".into());
        }
        verify_candidate_identity(&repository.root, &report.branch, &commit_head)?;
        verify_spec_and_policy(&project_root, report)?;

        phase = "record";
        let evidence = Evidence {
            schema_version: 2,
            workspace_id: report.workspace_id.clone(),
            task_id: report.task_id.clone(),
            task_revision_id: report.task_revision_id.clone(),
            spec_sha256: report.spec_sha256.clone(),
            validation_policy_sha256: report.validation_policy_sha256.clone(),
            candidate_head: candidate.clone(),
            candidate_sha256: report.candidate_sha256.clone(),
            commit_head: commit_head.clone(),
            commit_tree,
            reviewed_paths: reviewed.into_iter().collect(),
            candidate_commands: candidate_results.clone(),
            committed_commands: committed_results.clone(),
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
    .await;
    if let Err(error) = &result {
        let observed_head = git_text(&repository.root, &["rev-parse", "HEAD"]).ok();
        let evidence = serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "phase": phase,
            "error": error,
            "initial_head": candidate,
            "observed_head": observed_head,
            "candidate_sha256": report.candidate_sha256,
            "validation_policy_sha256": report.validation_policy_sha256,
            "candidate_commands": candidate_results,
            "committed_commands": committed_results,
        }))
        .map_err(|error| error.to_string())?;
        state
            .record_validation_failure(&report.execution_id, &evidence)
            .map_err(|failure| format!("{error}; failed to persist failure evidence: {failure}"))?;
    }
    result
}

pub(crate) fn verify_candidate_identity(
    root: &Path,
    branch: &str,
    head: &str,
) -> Result<(), String> {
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
            .any(|part| part.is_empty() || part == "." || part == ".." || part == ".git")
        && !value.starts_with(':')
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

/// Read the Git-visible candidate without modifying state or workspace.
pub fn inspect_candidate(root: &Path, execution_id: &str) -> Result<serde_json::Value, String> {
    let project = Project::load(root)?;
    let state = RepositoryState::open_read_only(&project.root)
        .map_err(|e| e.to_string())?
        .ok_or("no state")?;
    let context = state
        .validation_context(execution_id)
        .map_err(|e| e.to_string())?
        .ok_or("unknown execution")?;
    if Path::new(&context.project_root) != project.root {
        return Err("project ownership mismatch".into());
    }
    let repo = GitRepository::discover(&context.workspace_path)?;
    if repo.common_dir != state.paths().common_dir
        || repo.root != Path::new(&context.workspace_path)
    {
        return Err("workspace ownership mismatch".into());
    }
    if git_text(&repo.root, &["branch", "--show-current"])? != context.branch {
        return Err("workspace branch changed".into());
    }
    require_unstaged(&repo.root)?;
    let policy: serde_json::Value =
        serde_json::from_str(&context.policy_snapshot).map_err(|e| e.to_string())?;
    Ok(
        serde_json::json!({"execution_id":execution_id,"workspace_path":repo.root,"head":git_text(&repo.root,&["rev-parse","HEAD"])?,"status":context.status,"candidate_sha256":candidate_digest(&repo.root)?,"bound_candidate_sha256":policy["candidate_sha256"],"changed_paths":changed_paths(&repo.root)?}),
    )
}

/// Recover only a clean exact host commit proven by a pre-commit durable intent.
pub async fn retry_committed(
    root: &Path,
    execution_id: &str,
    expected_head: &str,
) -> Result<ValidationOutcome, String> {
    let project = Project::load(root)?;
    let _lock = RepositoryState::lock_repository(&project.root).map_err(|e| e.to_string())?;
    let mut state = RepositoryState::open(&project.root).map_err(|e| e.to_string())?;
    let report = request_from_locked_state(&project.root, execution_id, &state)?;
    let repo = GitRepository::discover(&report.workspace_path)?;
    if repo.root != report.workspace_path || repo.common_dir != state.paths().common_dir {
        return Err("workspace ownership mismatch".into());
    }
    let (parent, tree, raw): (String, String, Option<String>) = state
        .connection()
        .query_row(
            "SELECT parent,tree,evidence FROM commit_intents WHERE execution_id=?1",
            [execution_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| format!("no durable host commit intent: {e}"))?;
    let intent: serde_json::Value =
        serde_json::from_str(&raw.ok_or("missing reviewed commit intent")?)
            .map_err(|e| e.to_string())?;
    let attempt = state
        .recovery_context(execution_id)
        .map_err(|e| e.to_string())?
        .ok_or("missing execution attempt")?
        .attempt_id;
    if intent["attempt_id"] != attempt
        || parent != report.initial_head
        || intent["candidate_sha256"] != report.candidate_sha256
        || intent["validation_policy_sha256"] != report.validation_policy_sha256
        || intent["spec_sha256"] != report.spec_sha256
    {
        return Err("commit intent differs from admitted execution".into());
    }
    verify_candidate_identity(&repo.root, &report.branch, expected_head)?;
    if git_text(&repo.root, &["rev-list", "--parents", "-n", "1", "HEAD"])?
        != format!("{expected_head} {parent}")
        || git_text(&repo.root, &["rev-parse", "HEAD^{tree}"])? != tree
        || !changed_paths(&repo.root)?.is_empty()
    {
        return Err("commit is not the exact clean host-produced tree".into());
    }
    verify_spec_and_policy(&project.root, &report)?;
    let results = run_commands(
        &report,
        &repo.root,
        Duration::from_secs(report.validation_timeout_seconds),
    )
    .await;
    let checked = (|| {
        ensure_passed(&results, "post-commit retry")?;
        verify_candidate_identity(&repo.root, &report.branch, expected_head)?;
        if !changed_paths(&repo.root)?.is_empty() {
            return Err("retry mutated workspace".into());
        }
        verify_spec_and_policy(&project.root, &report)
    })();
    if let Err(error) = checked {
        let failure=serde_json::json!({"phase":"post-commit-retry","error":error,"observed_head":expected_head,"commands":results}).to_string();
        state
            .record_validation_failure(execution_id, failure.as_bytes())
            .map_err(|e| e.to_string())?;
        return Err(error);
    }
    let evidence=serde_json::json!({"schema_version":2,"task_id":report.task_id,"workspace_id":report.workspace_id,"task_revision_id":report.task_revision_id,"spec_sha256":report.spec_sha256,"validation_policy_sha256":report.validation_policy_sha256,"candidate_sha256":report.candidate_sha256,"candidate_head":parent,"commit_head":expected_head,"commit_tree":tree,"reviewed_paths":intent["reviewed_paths"],"candidate_commands":intent["candidate_commands"],"committed_commands":results,"human_acceptance":null,"provenance":"explicit-committed-retry"}).to_string();
    let evidence_id = format!("validation-{execution_id}");
    state
        .record_validation(ValidationRecord {
            id: &evidence_id,
            execution_id,
            task_revision_id: &report.task_revision_id,
            policy_revision: &report.validation_policy_sha256,
            code_head: expected_head,
            command: "host-committed-retry",
            exit_code: Some(0),
            evidence: evidence.as_bytes(),
        })
        .map_err(|e| e.to_string())?;
    Ok(ValidationOutcome::Validated {
        evidence_id,
        commit_head: expected_head.to_owned(),
    })
}
