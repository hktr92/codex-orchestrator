//! Git-backed workspace discovery and safe batch-worktree preparation.

use crate::project::{Project, TaskSpec};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepository {
    pub root: PathBuf,
    pub common_dir: PathBuf,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub id: String,
    pub path: PathBuf,
    pub common_dir: PathBuf,
    pub branch: String,
    pub base_ref: String,
    pub base_commit: String,
    pub head: String,
    pub strategy: WorkspaceStrategy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceStrategy {
    BatchWorktree,
    ExistingCheckout,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct WorktreeRecord {
    path: PathBuf,
    branch: Option<String>,
    prunable: bool,
}

fn git(path: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .map_err(|e| format!("spawn git {}: {e}", args.join(" ")))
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
        .map(|s| s.trim().to_owned())
        .map_err(|_| format!("git {} returned non-UTF-8 output", args.join(" ")))
}

impl GitRepository {
    pub fn discover(path: impl AsRef<Path>) -> Result<Self, String> {
        let requested = path
            .as_ref()
            .canonicalize()
            .map_err(|e| format!("resolve repository path: {e}"))?;
        let root = PathBuf::from(git_text(&requested, &["rev-parse", "--show-toplevel"])?)
            .canonicalize()
            .map_err(|e| format!("resolve Git root: {e}"))?;
        let common_dir = PathBuf::from(git_text(
            &root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?)
        .canonicalize()
        .map_err(|e| format!("resolve Git common directory: {e}"))?;
        Ok(Self { root, common_dir })
    }
    pub fn resolve_workspace(
        &self,
        project: &Project,
        task: &TaskSpec,
    ) -> Result<Workspace, String> {
        match project.config.workspace.strategy.as_str() {
            "batch-worktree" => self.prepare_batch(project, task),
            "existing-checkout" => self.existing_checkout(project),
            mode => Err(format!("unsupported workspace strategy {mode}")),
        }
    }
    fn base_ref(&self, branch: &str) -> Result<(String, String), String> {
        if !git(&self.root, &["check-ref-format", "--branch", branch])?
            .status
            .success()
        {
            return Err(format!("invalid configured base branch {branch:?}"));
        }
        let reference = format!("refs/heads/{branch}");
        let commit = git_text(
            &self.root,
            &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
        )
        .map_err(|_| format!("configured local base branch {branch:?} is missing"))?;
        Ok((reference, commit))
    }
    fn prepare_batch(&self, project: &Project, task: &TaskSpec) -> Result<Workspace, String> {
        let (base_ref, base_head) = self.base_ref(&project.config.base_branch)?;
        let prefix = task
            .metadata
            .id
            .split('-')
            .next()
            .ok_or("invalid task id")?;
        let branch = format!("batch/{}", prefix.to_ascii_lowercase());
        if !git(&self.root, &["check-ref-format", "--branch", &branch])?
            .status
            .success()
        {
            return Err(format!("invalid derived batch branch {branch:?}"));
        }
        let checkout = self
            .common_dir
            .parent()
            .ok_or("Git common directory has no parent")?;
        let name = checkout
            .file_name()
            .ok_or("repository checkout has no directory name")?;
        let mut sibling_name = OsString::from(name);
        sibling_name.push("-worktrees");
        let sibling_root = checkout.with_file_name(sibling_name);
        let destination = sibling_root.join(prefix.to_ascii_lowercase());
        let records = parse_worktree_list(
            &git(&self.root, &["worktree", "list", "--porcelain", "-z"])?.stdout,
        )?;
        let branch_ref = format!("refs/heads/{branch}");
        if let Some(record) = records
            .iter()
            .find(|r| r.branch.as_deref() == Some(&branch_ref))
        {
            if record.prunable || !record.path.is_dir() {
                return Err(format!(
                    "worktree {} is missing or stale; inspect git worktree list",
                    record.path.display()
                ));
            }
            if !sibling_root.is_dir() {
                return Err(format!(
                    "batch branch {branch} is checked out at unexpected path {}; expected {}",
                    record.path.display(),
                    destination.display()
                ));
            }
            let actual = record
                .path
                .canonicalize()
                .map_err(|e| format!("resolve worktree path: {e}"))?;
            let expected_parent = sibling_root.canonicalize().map_err(|e| {
                format!(
                    "resolve expected worktree parent {}: {e}",
                    sibling_root.display()
                )
            })?;
            let expected = expected_parent.join(prefix.to_ascii_lowercase());
            if actual != expected {
                return Err(format!(
                    "batch branch {branch} is checked out at unexpected path {}; expected {}",
                    actual.display(),
                    expected.display()
                ));
            }
            self.assert_clean_branch(&actual, &branch)?;
            let head = git_text(&actual, &["rev-parse", "HEAD"])?;
            let merge_base = git_text(&actual, &["merge-base", &base_ref, "HEAD"])
                .map_err(|_| format!("batch branch {branch} has no ancestry with {base_ref}"))?;
            return self.workspace(
                actual,
                branch,
                base_ref,
                merge_base,
                head,
                WorkspaceStrategy::BatchWorktree,
            );
        }
        if destination.exists() || fs::symlink_metadata(&destination).is_ok() {
            return Err(format!(
                "worktree destination already exists: {}; inspect it, no files overwritten",
                destination.display()
            ));
        }
        fs::create_dir_all(&sibling_root).map_err(|e| format!("create worktree parent: {e}"))?;
        let parent = sibling_root
            .canonicalize()
            .map_err(|e| format!("resolve worktree parent: {e}"))?;
        if parent != sibling_root {
            return Err("worktree parent resolves through a symlink; refusing destination".into());
        }
        let exists = git(
            &self.root,
            &["show-ref", "--verify", "--quiet", &branch_ref],
        )?
        .status
        .success();
        let workspace_base = if exists {
            git_text(&self.root, &["merge-base", &base_ref, &branch_ref]).map_err(|_| {
                format!("existing batch branch {branch} has no ancestry with {base_ref}")
            })?
        } else {
            base_head.clone()
        };
        let path_arg = destination
            .to_str()
            .ok_or("worktree destination is not valid UTF-8")?;
        let output = if exists {
            git(&self.root, &["worktree", "add", path_arg, &branch])?
        } else {
            git(
                &self.root,
                &["worktree", "add", "-b", &branch, path_arg, &base_ref],
            )?
        };
        if !output.status.success() {
            return Err(format!(
                "git worktree add failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let path = destination
            .canonicalize()
            .map_err(|e| format!("resolve created worktree: {e}"))?;
        self.assert_clean_branch(&path, &branch)?;
        let head = git_text(&path, &["rev-parse", "HEAD"])?;
        self.workspace(
            path,
            branch,
            base_ref,
            workspace_base,
            head,
            WorkspaceStrategy::BatchWorktree,
        )
    }
    fn existing_checkout(&self, project: &Project) -> Result<Workspace, String> {
        let (base_ref, base_head) = self.base_ref(&project.config.base_branch)?;
        let branch = git_text(&self.root, &["branch", "--show-current"])?;
        if branch != project.config.base_branch {
            return Err(format!(
                "existing-checkout branch is {branch:?}; expected configured base branch {:?}",
                project.config.base_branch
            ));
        }
        self.assert_clean_branch(&self.root, &branch)?;
        let head = git_text(&self.root, &["rev-parse", "HEAD"])?;
        self.workspace(
            self.root.clone(),
            branch,
            base_ref,
            base_head,
            head,
            WorkspaceStrategy::ExistingCheckout,
        )
    }
    fn assert_clean_branch(&self, path: &Path, expected: &str) -> Result<(), String> {
        let branch = git_text(path, &["branch", "--show-current"])?;
        if branch != expected {
            return Err(format!(
                "workspace branch is {branch:?}; expected {expected:?}"
            ));
        }
        let status = git(
            path,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        if !status.status.success() {
            return Err("git status failed while checking workspace cleanliness".into());
        }
        if !status.stdout.is_empty() {
            return Err(format!(
                "workspace {} has uncommitted changes",
                path.display()
            ));
        }
        Ok(())
    }
    fn workspace(
        &self,
        path: PathBuf,
        branch: String,
        base_ref: String,
        base_commit: String,
        head: String,
        strategy: WorkspaceStrategy,
    ) -> Result<Workspace, String> {
        let mut digest = Sha256::new();
        digest.update(self.common_dir.as_os_str().as_encoded_bytes());
        digest.update([0]);
        digest.update(path.as_os_str().as_encoded_bytes());
        digest.update([0]);
        digest.update(branch.as_bytes());
        let id = format!("ws-{:x}", digest.finalize());
        Ok(Workspace {
            id,
            path,
            common_dir: self.common_dir.clone(),
            branch,
            base_ref,
            base_commit,
            head,
            strategy,
        })
    }
}

impl Workspace {
    pub fn verify_task_spec(&self, project: &Project, task: &TaskSpec) -> Result<PathBuf, String> {
        let repository = GitRepository::discover(&self.path)?;
        if repository.common_dir != self.common_dir {
            return Err("workspace Git common directory changed".into());
        }
        let branch = git_text(&self.path, &["branch", "--show-current"])?;
        if branch != self.branch {
            return Err(format!(
                "workspace branch changed from {} to {branch}",
                self.branch
            ));
        }
        let head = git_text(&self.path, &["rev-parse", "HEAD"])?;
        if head != self.head {
            return Err(format!(
                "workspace HEAD changed from {} to {head}",
                self.head
            ));
        }
        let status = git(
            &self.path,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        if !status.status.success() || !status.stdout.is_empty() {
            return Err("workspace is dirty or git status failed".into());
        }
        let relative = task
            .path
            .strip_prefix(&project.root)
            .map_err(|_| "task spec is outside project root".to_owned())?;
        let spec = self
            .path
            .join(relative)
            .canonicalize()
            .map_err(|e| format!("resolve workspace task spec: {e}"))?;
        if !spec.starts_with(&repository.root) {
            return Err("workspace task spec resolves outside the workspace repository".into());
        }
        if fs::read(&spec).map_err(|e| format!("read workspace task spec: {e}"))? != task.bytes {
            return Err("workspace task specification differs from exact source bytes".into());
        }
        Ok(spec)
    }
}

fn parse_worktree_list(bytes: &[u8]) -> Result<Vec<WorktreeRecord>, String> {
    let mut records = Vec::new();
    let mut fields = Vec::<&[u8]>::new();
    for field in bytes.split(|b| *b == 0) {
        if field.is_empty() {
            if !fields.is_empty() {
                records.push(parse_worktree_record(&fields)?);
                fields.clear();
            }
        } else {
            fields.push(field);
        }
    }
    if !fields.is_empty() {
        records.push(parse_worktree_record(&fields)?);
    }
    Ok(records)
}
fn parse_worktree_record(fields: &[&[u8]]) -> Result<WorktreeRecord, String> {
    let mut path = None;
    let mut branch = None;
    let mut prunable = false;
    for field in fields {
        if let Some(value) = field.strip_prefix(b"worktree ") {
            #[cfg(unix)]
            {
                path = Some(PathBuf::from(OsString::from_vec(value.to_vec())));
            }
            #[cfg(not(unix))]
            {
                path = Some(PathBuf::from(
                    String::from_utf8(value.to_vec())
                        .map_err(|_| "non-UTF-8 worktree path unsupported")?,
                ));
            }
        } else if let Some(value) = field.strip_prefix(b"branch ") {
            branch = Some(
                String::from_utf8(value.to_vec())
                    .map_err(|_| "non-UTF-8 worktree branch".to_owned())?,
            );
        } else if field.starts_with(b"prunable") {
            prunable = true;
        }
    }
    Ok(WorktreeRecord {
        path: path.ok_or_else(|| "worktree record has no path".to_owned())?,
        branch,
        prunable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Fixture {
        parent: PathBuf,
        root: PathBuf,
        project: Project,
        task: TaskSpec,
    }
    impl Fixture {
        fn new() -> Self {
            let n = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let parent = std::env::temp_dir().join(format!(
                "orchestrator git fixture {} {n} {}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let root = parent.join("repo with spaces");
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
            let config = "schema_version=1\ntasks_dir=\"tasks\"\nbase_branch=\"main\"\nremote=\"origin\"\n[workspace]\nstrategy=\"batch-worktree\"\n[defaults]\nmodel=\"fixture\"\neffort=\"medium\"\n[policy]\nnetwork=false\napproval_mode=\"never\"\n[commands]\npreflight=[]\nvalidation=[[\"true\"]]\n[runtime]\nstartup_timeout_seconds=10\nrequest_timeout_seconds=30\nshutdown_timeout_seconds=3\n";
            fs::write(root.join("orchestrator.toml"), config).unwrap();
            let spec = b"---\n{\"id\":\"B1-0003\",\"codex\":{},\"depends_on\":[],\"preflight\":[],\"validation\":[[\"true\"]]}\n---\n# fixture\n";
            fs::write(root.join("tasks/B1-0003.md"), spec).unwrap();
            fs::write(root.join("README"), "fixture\n").unwrap();
            git(&["add", "."]);
            git(&["commit", "-m", "fixture"]);
            let project = Project::load(&root).unwrap();
            let task = project.tasks[0].clone();
            Self {
                parent,
                root,
                project,
                task,
            }
        }
        fn repo(&self) -> GitRepository {
            GitRepository::discover(&self.root).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.parent);
            let _ = fs::remove_dir_all(self.parent.with_file_name("repo with spaces-worktrees"));
        }
    }
    #[test]
    fn discovers_and_reuses_batch_worktree_with_spaces_and_exact_task_bytes() {
        let f = Fixture::new();
        let repo = f.repo();
        let first = repo.resolve_workspace(&f.project, &f.task).unwrap();
        assert_eq!(first.branch, "batch/b1");
        assert!(
            first
                .path
                .to_string_lossy()
                .contains("repo with spaces-worktrees")
        );
        assert_eq!(first.base_ref, "refs/heads/main");
        assert_eq!(first.head, first.base_commit);
        assert_eq!(first, repo.resolve_workspace(&f.project, &f.task).unwrap());
        assert_eq!(
            fs::read(first.verify_task_spec(&f.project, &f.task).unwrap()).unwrap(),
            f.task.bytes
        );
    }
    #[test]
    fn rejects_dirty_worktree_without_resetting_it() {
        let f = Fixture::new();
        let repo = f.repo();
        let w = repo.resolve_workspace(&f.project, &f.task).unwrap();
        fs::write(w.path.join("user change"), "keep").unwrap();
        assert!(
            repo.resolve_workspace(&f.project, &f.task)
                .unwrap_err()
                .contains("uncommitted changes")
        );
        assert_eq!(fs::read(w.path.join("user change")).unwrap(), b"keep");
    }
    #[test]
    fn rejects_branch_conflicts_stale_paths_and_spec_mismatch() {
        let f = Fixture::new();
        let repo = f.repo();
        let foreign = f.parent.join("foreign checkout");
        let root = f.root.to_str().unwrap();
        let foreign_arg = foreign.to_str().unwrap();
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["worktree", "add", "-b", "batch/b1", foreign_arg, "main"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            repo.resolve_workspace(&f.project, &f.task)
                .unwrap_err()
                .contains("unexpected path")
        );

        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["worktree", "remove", foreign_arg])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let workspace = repo.resolve_workspace(&f.project, &f.task).unwrap();
        let mut changed_task = f.task.clone();
        changed_task.bytes.push(b' ');
        assert!(
            workspace
                .verify_task_spec(&f.project, &changed_task)
                .unwrap_err()
                .contains("differs from exact source bytes")
        );
        fs::remove_dir_all(&workspace.path).unwrap();
        assert!(
            repo.resolve_workspace(&f.project, &f.task)
                .unwrap_err()
                .contains("missing or stale")
        );
    }
    #[test]
    fn identity_includes_repository_and_workspace_context() {
        let a = Fixture::new();
        let b = Fixture::new();
        let wa = a.repo().resolve_workspace(&a.project, &a.task).unwrap();
        let wb = b.repo().resolve_workspace(&b.project, &b.task).unwrap();
        assert_ne!(wa.id, wb.id);
        assert_ne!(wa.common_dir, wb.common_dir);
    }
    #[test]
    fn existing_checkout_mode_checks_configured_branch_and_clean_state() {
        let f = Fixture::new();
        let repo = f.repo();
        let mut project = f.project.clone();
        project.config.workspace.strategy = "existing-checkout".into();
        let workspace = repo.resolve_workspace(&project, &f.task).unwrap();
        assert_eq!(workspace.path, f.root);
        assert_eq!(workspace.strategy, WorkspaceStrategy::ExistingCheckout);
        fs::write(f.root.join("dirty"), "keep").unwrap();
        assert!(
            repo.resolve_workspace(&project, &f.task)
                .unwrap_err()
                .contains("uncommitted changes")
        );
        fs::remove_file(f.root.join("dirty")).unwrap();
        let switched = Command::new("git")
            .arg("-C")
            .arg(&f.root)
            .args(["switch", "-c", "other"])
            .output()
            .unwrap();
        assert!(
            switched.status.success(),
            "{}",
            String::from_utf8_lossy(&switched.stderr)
        );
        assert!(
            repo.resolve_workspace(&project, &f.task)
                .unwrap_err()
                .contains("expected configured base branch")
        );
    }
    #[cfg(unix)]
    #[test]
    fn parses_nul_delimited_worktree_paths_with_spaces_and_newlines() {
        let records = parse_worktree_list(
            b"worktree /tmp/dir with\nnewline\0HEAD abc\0branch refs/heads/batch/b1\0\0",
        )
        .unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].path, PathBuf::from("/tmp/dir with\nnewline"));
        assert_eq!(records[0].branch.as_deref(), Some("refs/heads/batch/b1"));
    }
}
