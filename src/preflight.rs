//! Bounded argv-based project preflight execution.

use crate::workspace::{GitRepository, Workspace};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::timeout,
};

pub const MAX_OUTPUT_BYTES: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightCommandResult {
    pub argv: Vec<String>,
    pub status: Option<i32>,
    pub duration: Duration,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightReport {
    pub commands: Vec<PreflightCommandResult>,
    pub passed: bool,
    pub error: Option<String>,
}

#[cfg(unix)]
fn isolate_command(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.as_std_mut().process_group(0);
}

#[cfg(not(unix))]
fn isolate_command(_command: &mut Command) {}

fn terminate_group(pid: Option<u32>, child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // The child was placed in a fresh process group immediately before spawning.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    } else {
        let _ = child.start_kill();
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        let _ = child.start_kill();
    }
}

async fn drain_bounded<R: AsyncRead + Unpin>(mut reader: R) -> std::io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        match reader.read(&mut buffer).await? {
            0 => break,
            count => {
                let keep = MAX_OUTPUT_BYTES.saturating_sub(captured.len()).min(count);
                captured.extend_from_slice(&buffer[..keep]);
            }
        }
    }
    Ok(captured)
}

pub(crate) async fn run_command(
    argv: &[String],
    cwd: &Path,
    command_timeout: Duration,
) -> PreflightCommandResult {
    run_command_env(argv, cwd, command_timeout, &[]).await
}

pub(crate) async fn run_command_env(
    argv: &[String],
    cwd: &Path,
    command_timeout: Duration,
    env: &[(&str, &str)],
) -> PreflightCommandResult {
    let started = Instant::now();
    if argv.is_empty() {
        return PreflightCommandResult {
            argv: Vec::new(),
            status: None,
            duration: started.elapsed(),
            stdout: String::new(),
            stderr: String::new(),
            error: Some("command argv must not be empty".into()),
        };
    }
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .current_dir(cwd)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    isolate_command(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return PreflightCommandResult {
                argv: argv.to_vec(),
                status: None,
                duration: started.elapsed(),
                stdout: String::new(),
                stderr: String::new(),
                error: Some(format!("spawn failed: {error}")),
            };
        }
    };
    let child_id = child.id();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let mut out_task = tokio::spawn(drain_bounded(stdout));
    let mut err_task = tokio::spawn(drain_bounded(stderr));
    let result = timeout(command_timeout, child.wait()).await;
    let (status, error) = match result {
        Ok(Ok(status)) => (
            Some(status.code().unwrap_or(-1)),
            (!status.success()).then(|| format!("command exited with {status}")),
        ),
        Ok(Err(error)) => (None, Some(format!("wait failed: {error}"))),
        Err(_) => {
            terminate_group(child_id, &mut child);
            let _ = timeout(Duration::from_secs(2), child.wait()).await;
            (
                None,
                Some(format!(
                    "command timed out after {} ms",
                    command_timeout.as_millis()
                )),
            )
        }
    };
    let drain_result = timeout(command_timeout.saturating_sub(started.elapsed()), async {
        let (stdout, stderr) = tokio::join!(&mut out_task, &mut err_task);
        (stdout, stderr)
    })
    .await;
    let (stdout, stderr, error) = match drain_result {
        Ok((Ok(Ok(stdout)), Ok(Ok(stderr)))) => (stdout, stderr, error),
        Ok(_) => (
            Vec::new(),
            Vec::new(),
            Some("command output capture failed".into()),
        ),
        Err(_) => {
            terminate_group(child_id, &mut child);
            out_task.abort();
            err_task.abort();
            (
                Vec::new(),
                Vec::new(),
                error
                    .or_else(|| Some("command output streams did not close before timeout".into())),
            )
        }
    };
    // A shell may exit successfully while a background child has closed its pipes.
    // The command must not be allowed to leave that process group running.
    #[cfg(unix)]
    let error = if let Some(pid) = child_id {
        let remaining = unsafe { libc::kill(-(pid as i32), 0) };
        if remaining == 0 {
            terminate_group(child_id, &mut child);
            error.or_else(|| Some("command left descendants running".into()))
        } else {
            error
        }
    } else {
        error
    };
    PreflightCommandResult {
        argv: argv.to_vec(),
        status,
        duration: started.elapsed(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        error,
    }
}

/// Execute effective preflight commands sequentially in the selected workspace.
/// Git, branch, clean-state and exact task-byte invariants are checked before and after.
pub async fn run_preflight(
    workspace: &Workspace,
    project_root: &Path,
    task_path: &Path,
    task_bytes: &[u8],
    commands: &[Vec<String>],
    command_timeout: Duration,
) -> PreflightReport {
    let mut report = PreflightReport {
        commands: Vec::new(),
        passed: false,
        error: None,
    };
    let repository = match GitRepository::discover(&workspace.path) {
        Ok(repo) => repo,
        Err(error) => {
            report.error = Some(error);
            return report;
        }
    };
    if repository.common_dir != workspace.common_dir {
        report.error = Some("workspace Git common directory changed".into());
        return report;
    }
    let before_head = match git_text(&workspace.path, &["rev-parse", "HEAD"]) {
        Ok(value) => value,
        Err(error) => {
            report.error = Some(error);
            return report;
        }
    };
    if before_head != workspace.head {
        report.error = Some("workspace HEAD changed before preflight".into());
        return report;
    }
    let before_branch = match git_text(&workspace.path, &["branch", "--show-current"]) {
        Ok(value) => value,
        Err(error) => {
            report.error = Some(error);
            return report;
        }
    };
    if before_branch != workspace.branch {
        report.error = Some("workspace branch changed before preflight".into());
        return report;
    }
    if let Err(error) = check_clean(&workspace.path) {
        report.error = Some(error);
        return report;
    }
    let relative = match task_path.strip_prefix(project_root) {
        Ok(path) => path,
        Err(_) => {
            report.error = Some("task spec is outside project root".into());
            return report;
        }
    };
    let spec_path = match workspace.path.join(relative).canonicalize() {
        Ok(path) => path,
        Err(error) => {
            report.error = Some(format!("resolve workspace task spec: {error}"));
            return report;
        }
    };
    if !spec_path.starts_with(&repository.root) {
        report.error = Some("workspace task spec resolves outside repository".into());
        return report;
    }
    match std::fs::read(&spec_path) {
        Ok(bytes) if bytes == task_bytes => {}
        Ok(_) => {
            report.error =
                Some("workspace task specification differs from exact source bytes".into());
            return report;
        }
        Err(error) => {
            report.error = Some(format!("read workspace task spec: {error}"));
            return report;
        }
    }
    for argv in commands {
        if argv.is_empty() || argv.iter().any(|arg| arg.trim().is_empty()) {
            report.error = Some("preflight argv must be nonempty".into());
            return report;
        }
        let result = run_command(argv, &workspace.path, command_timeout).await;
        let failed = result.error.is_some();
        report.commands.push(result);
        if failed {
            report.error = Some("preflight command failed".into());
            return report;
        }
    }
    let after_head = match git_text(&workspace.path, &["rev-parse", "HEAD"]) {
        Ok(value) => value,
        Err(error) => {
            report.error = Some(error);
            return report;
        }
    };
    let after_branch = match git_text(&workspace.path, &["branch", "--show-current"]) {
        Ok(value) => value,
        Err(error) => {
            report.error = Some(error);
            return report;
        }
    };
    if after_branch != workspace.branch {
        report.error = Some("preflight changed workspace branch".into());
        return report;
    }
    if after_head != before_head {
        report.error = Some("preflight changed workspace HEAD".into());
        return report;
    }
    if let Err(error) = check_clean(&workspace.path) {
        report.error = Some(format!("preflight left workspace dirty: {error}"));
        return report;
    }
    match std::fs::read(&spec_path) {
        Ok(bytes) if bytes == task_bytes => {}
        Ok(_) => {
            report.error = Some("preflight changed exact task specification bytes".into());
            return report;
        }
        Err(error) => {
            report.error = Some(format!("read task specification after preflight: {error}"));
            return report;
        }
    }
    report.passed = true;
    report
}

fn git_text(path: &Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .map_err(|error| format!("spawn git {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|_| "git returned non-UTF-8 output".into())
}
fn check_clean(path: &Path) -> Result<(), String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .output()
        .map_err(|error| format!("spawn git status: {error}"))?;
    if !output.status.success() {
        return Err("git status failed".into());
    }
    if !output.stdout.is_empty() {
        return Err("workspace contains uncommitted changes".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        project::{Project, TaskSpec},
        workspace::GitRepository,
    };
    use std::{
        fs,
        path::PathBuf,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
        time::SystemTime,
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Fixture {
        parent: PathBuf,
        project: Project,
        task: TaskSpec,
        workspace: Workspace,
    }
    impl Fixture {
        fn new() -> Self {
            let n = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let parent = std::env::temp_dir().join(format!(
                "preflight fixture {} {n} {}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let root = parent.join("repo");
            fs::create_dir_all(root.join("tasks")).unwrap();
            let git = |args: &[&str]| {
                let out = Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            };
            git(&["init", "-b", "main"]);
            git(&["config", "user.name", "Fixture"]);
            git(&["config", "user.email", "fixture@example.invalid"]);
            fs::write(root.join("orchestrator.toml"), "schema_version=1\ntasks_dir=\"tasks\"\nbase_branch=\"main\"\nremote=\"origin\"\n[workspace]\nstrategy=\"batch-worktree\"\n[defaults]\nmodel=\"fixture\"\neffort=\"medium\"\n[policy]\nnetwork=false\napproval_mode=\"never\"\n[commands]\npreflight=[]\nvalidation=[[\"true\"]]\n[runtime]\nstartup_timeout_seconds=10\nrequest_timeout_seconds=30\nshutdown_timeout_seconds=3\n").unwrap();
            let bytes = b"---\n{\"id\":\"B1-0003\",\"codex\":{},\"depends_on\":[],\"preflight\":[],\"validation\":[[\"true\"]]}\n---\n# fixture\n";
            fs::write(root.join("tasks/B1-0003.md"), bytes).unwrap();
            fs::write(root.join("seed"), "seed").unwrap();
            git(&["add", "."]);
            git(&["commit", "-m", "fixture"]);
            let project = Project::load(&root).unwrap();
            let task = project.tasks[0].clone();
            let repo = GitRepository::discover(&root).unwrap();
            let workspace = repo.resolve_workspace(&project, &task).unwrap();
            Self {
                parent,
                project,
                task,
                workspace,
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.parent);
            let _ = fs::remove_dir_all(self.parent.with_file_name("repo-worktrees"));
        }
    }
    #[tokio::test]
    async fn runs_argv_in_workspace_and_captures_bounded_success_evidence() {
        let f = Fixture::new();
        let report = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec!["pwd".into()]],
            Duration::from_secs(2),
        )
        .await;
        assert!(report.passed, "{report:?}");
        assert_eq!(report.commands[0].status, Some(0));
        assert!(
            report.commands[0]
                .stdout
                .contains(f.workspace.path.to_str().unwrap())
        );
        assert!(report.commands[0].duration.as_millis() < 2000);
    }
    #[tokio::test]
    async fn reports_nonzero_spawn_timeout_dirty_head_and_spec_mismatch_without_success() {
        let f = Fixture::new();
        let failed = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec!["false".into()]],
            Duration::from_secs(2),
        )
        .await;
        assert!(!failed.passed);
        assert_eq!(failed.commands[0].status, Some(1));
        assert!(failed.commands[0].error.is_some());
        let spawn = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec!["/not/a/real/program".into()]],
            Duration::from_secs(2),
        )
        .await;
        assert!(!spawn.passed);
        assert!(
            spawn.commands[0]
                .error
                .as_deref()
                .unwrap()
                .contains("spawn failed")
        );
        let timeout_result = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec!["sleep".into(), "2".into()]],
            Duration::from_millis(30),
        )
        .await;
        assert!(!timeout_result.passed);
        assert!(
            timeout_result.commands[0]
                .error
                .as_deref()
                .unwrap()
                .contains("timed out")
        );
        let background = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec!["sh".into(), "-c".into(), "sleep 2 & exit 0".into()]],
            Duration::from_millis(50),
        )
        .await;
        assert!(!background.passed);
        assert!(
            background.commands[0]
                .error
                .as_deref()
                .unwrap()
                .contains("output streams")
        );
        assert!(background.commands[0].duration < Duration::from_secs(1));
    }
    #[tokio::test]
    async fn rejects_preexisting_dirty_workspace_and_changed_spec_before_command() {
        let f = Fixture::new();
        fs::write(f.workspace.path.join("dirty"), "x").unwrap();
        let report = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec!["true".into()]],
            Duration::from_secs(1),
        )
        .await;
        assert!(!report.passed);
        assert!(report.commands.is_empty());
        assert!(report.error.unwrap().contains("uncommitted"));

        let f = Fixture::new();
        let mut changed_bytes = f.task.bytes.clone();
        changed_bytes.push(b' ');
        let report = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &changed_bytes,
            &[vec!["true".into()]],
            Duration::from_secs(1),
        )
        .await;
        assert!(!report.passed);
        assert!(report.commands.is_empty());
        assert!(
            report
                .error
                .unwrap()
                .contains("differs from exact source bytes")
        );
    }
    #[tokio::test]
    async fn rejects_head_changes_and_worktree_mutation_after_commands() {
        let f = Fixture::new();
        let head_change = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec![
                "git".into(),
                "-c".into(),
                "user.name=Fixture".into(),
                "-c".into(),
                "user.email=fixture@example.invalid".into(),
                "commit".into(),
                "--allow-empty".into(),
                "-m".into(),
                "preflight".into(),
            ]],
            Duration::from_secs(2),
        )
        .await;
        assert!(!head_change.passed);
        assert!(
            head_change
                .error
                .unwrap()
                .contains("changed workspace HEAD")
        );

        let f = Fixture::new();
        let mutation = run_preflight(
            &f.workspace,
            &f.project.root,
            &f.task.path,
            &f.task.bytes,
            &[vec![
                "sh".into(),
                "-c".into(),
                "touch generated-by-preflight".into(),
            ]],
            Duration::from_secs(2),
        )
        .await;
        assert!(!mutation.passed);
        assert!(mutation.error.unwrap().contains("left workspace dirty"));
    }
}

#[cfg(all(test, unix))]
mod bounded_command_regressions {
    use super::*;

    #[tokio::test]
    async fn output_capture_is_bounded_even_for_large_streams() {
        let argv = vec![
            "sh".into(),
            "-c".into(),
            "head -c 262144 /dev/zero; head -c 262144 /dev/zero >&2".into(),
        ];
        let result = run_command(&argv, Path::new("."), Duration::from_secs(5)).await;
        assert!(result.error.is_none(), "{result:?}");
        assert_eq!(result.stdout.len(), MAX_OUTPUT_BYTES);
        assert_eq!(result.stderr.len(), MAX_OUTPUT_BYTES);
    }

    #[tokio::test]
    async fn closed_output_does_not_allow_a_background_process_to_escape() {
        let argv = vec![
            "sh".into(),
            "-c".into(),
            "sleep 5 </dev/null >/dev/null 2>&1 & exit 0".into(),
        ];
        let result = run_command(&argv, Path::new("."), Duration::from_secs(1)).await;
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("descendants")),
            "{result:?}"
        );
    }
}
