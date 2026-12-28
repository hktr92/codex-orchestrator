//! Offline workspace preparation. Never starts an agent, advances a branch or publishes.
use crate::{
    project::Project,
    repositories::Scope,
    state::{RepositoryLock, RepositoryState},
    workspace::{GitRepository, git_text},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TargetMode {
    Worktree,
    IndependentClone,
}

#[derive(Serialize)]
pub struct PreparedWorkspace {
    task: String,
    spec_sha256: String,
    mode: TargetMode,
    revisions: BTreeMap<String, String>,
    writable_roots: Vec<PathBuf>,
    context: Vec<PathBuf>,
    #[serde(skip)]
    _locks: Vec<RepositoryLock>,
}

impl PreparedWorkspace {
    pub fn cwd(&self) -> &Path {
        &self.writable_roots[0]
    }
    pub fn writable_roots(&self) -> &[PathBuf] {
        &self.writable_roots
    }

    /// The caller retains the locks for the lifetime of the prepared workspace.
    pub fn prepare(
        root: &Path,
        id: &str,
        destination: &Path,
        mode: TargetMode,
    ) -> Result<Self, String> {
        let project = Project::inspect(root)?;
        let inventory = project
            .inventory
            .as_ref()
            .ok_or("workspace preparation requires a repositories table")?;
        let task = project
            .tasks
            .iter()
            .find(|t| t.metadata.id == id)
            .ok_or("unknown task ID")?;
        let scope = Scope::resolve(&task.metadata, Some(inventory))?;
        let mut locks = BTreeMap::new();
        let mut revisions = BTreeMap::new();
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(|e| format!("destination parent: {e}"))?;
        let dest = parent.join(
            destination
                .file_name()
                .ok_or("expected a new workspace directory")?,
        );
        if dest.starts_with(&project.root)
            || inventory.values().any(|repo| dest.starts_with(&repo.path))
        {
            return Err("workspace must be outside the project and source checkouts".into());
        }
        if parent.ancestors().any(|dir| dir.join(".git").exists()) {
            return Err("workspace destination must not be inside another Git checkout".into());
        }
        // Linked worktrees of the same repository share the same lock identity.
        for name in scope.targets.iter().chain(&scope.context) {
            let repo = &inventory[name];
            if repo.gitlink.as_ref().is_some_and(|pin| pin != &repo.head) {
                return Err(format!("gitlink drift for {name}"));
            }
            let common = GitRepository::discover(&repo.path)?.common_dir;
            if dest.starts_with(&common) {
                return Err("workspace overlaps Git metadata".into());
            }
            if locks.insert(common, &repo.path).is_some() {
                return Err("duplicate repository lock identity".into());
            }
            revisions.insert(name.clone(), repo.head.clone());
        }
        let guards = locks
            .values()
            .map(|path| RepositoryState::lock_repository(path).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        for (name, head) in &revisions {
            let source = &inventory[name].path;
            if git_text(source, &["rev-parse", "HEAD"])? != *head {
                return Err(format!("HEAD changed for {name} during preparation"));
            }
            // Reject links before creating any files. They could point into another
            // checkout or require a nested repository with its own access policy.
            let rows = git_text(source, &["ls-tree", "-r", head])?;
            if rows
                .lines()
                .any(|line| !line.starts_with("100644 blob ") && !line.starts_with("100755 blob "))
            {
                return Err(format!("unsupported symlink or nested gitlink in {name}"));
            }
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dest)
            .map_err(|e| format!("create new workspace {}: {e}", dest.display()))?;
        let mut workspace = Self {
            task: id.into(),
            spec_sha256: task.sha256.clone(),
            mode,
            revisions,
            writable_roots: Vec::new(),
            context: Vec::new(),
            _locks: guards,
        };
        let materialize = || -> Result<(), String> {
            for name in scope.targets {
                let repo = &inventory[&name];
                let path = dest.join(&name);
                let target = path.to_str().ok_or("non-UTF-8 workspace path")?;
                match mode {
                    TargetMode::Worktree => {
                        git_text(
                            &repo.path,
                            &[
                                "-c",
                                "core.hooksPath=/dev/null",
                                "worktree",
                                "add",
                                "--detach",
                                "--",
                                target,
                                &repo.head,
                            ],
                        )?;
                    }
                    TargetMode::IndependentClone => {
                        git_text(
                            &repo.path,
                            &["clone", "--no-local", "--no-checkout", "--", ".", target],
                        )?;
                        git_text(
                            &path,
                            &[
                                "-c",
                                "core.hooksPath=/dev/null",
                                "checkout",
                                "--detach",
                                &repo.head,
                            ],
                        )?;
                        git_text(&path, &["remote", "remove", "origin"])?;
                        if path.join(".git/objects/info/alternates").exists()
                            || !git_text(&path, &["remote"])?.is_empty()
                        {
                            return Err(format!("clone {name} has shared objects or remotes"));
                        }
                    }
                }
                let actual = GitRepository::discover(&path)?;
                let common = GitRepository::discover(&repo.path)?.common_dir;
                if actual.root != path
                    || (actual.common_dir == common) != (mode == TargetMode::Worktree)
                    || git_text(&path, &["rev-parse", "HEAD"])? != repo.head
                    || !git_text(
                        &path,
                        &["status", "--porcelain=v1", "--untracked-files=all"],
                    )?
                    .is_empty()
                {
                    return Err(format!("unexpected checkout for {name}"));
                }
                workspace.writable_roots.push(path);
            }
            for name in scope.context {
                let repo = &inventory[&name];
                let path = dest.join(&name);
                snapshot(&repo.path, &repo.head, &path)
                    .map_err(|e| format!("snapshot {name}: {e}"))?;
                workspace.context.push(path);
            }
            if fs::read(&task.path).map_err(|e| e.to_string())? != task.bytes {
                return Err("task specification changed during preparation".into());
            }
            let mut manifest =
                File::create_new(dest.join(".orchestrator.json")).map_err(|e| e.to_string())?;
            serde_json::to_writer_pretty(&mut manifest, &workspace).map_err(|e| e.to_string())?;
            manifest.sync_all().map_err(|e| e.to_string())
        };
        materialize()
            .map_err(|e| format!("incomplete workspace retained at {}: {e}", dest.display()))?;
        Ok(workspace)
    }
}

// Read raw blobs, bypassing checkout filters and export-ignore/export-subst.
fn snapshot(repo: &Path, head: &str, dest: &Path) -> io::Result<()> {
    let tree = Command::new("git")
        .current_dir(repo)
        .args(["ls-tree", "-rz", head])
        .output()?;
    if !tree.status.success() {
        return Err(io::Error::other("cannot list snapshot tree"));
    }
    fs::create_dir(dest)?;
    let mut directories = std::collections::BTreeSet::from([dest.to_owned()]);
    let mut child = Command::new("git")
        .current_dir(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> io::Result<()> {
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        for entry in tree.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let invalid = || io::Error::other("invalid snapshot entry");
            let (meta, name) = std::str::from_utf8(entry)
                .map_err(|_| invalid())?
                .split_once('\t')
                .ok_or_else(invalid)?;
            let (mode, oid) = meta.split_once(" blob ").ok_or_else(invalid)?;
            if !matches!(mode, "100644" | "100755")
                || Path::new(name)
                    .components()
                    .any(|c| !matches!(c,Component::Normal(p) if p!=".git"))
            {
                return Err(invalid());
            }
            let path = dest.join(name);
            let parent = path.parent().ok_or_else(invalid)?;
            fs::create_dir_all(parent)?;
            directories.extend(
                parent
                    .ancestors()
                    .take_while(|p| *p != dest)
                    .map(Path::to_owned),
            );
            let mut file = File::create_new(path)?;
            writeln!(input, "{oid}")?;
            let mut header = String::new();
            output.read_line(&mut header)?;
            let len = header
                .trim_end()
                .strip_prefix(&format!("{oid} blob "))
                .ok_or_else(invalid)?
                .parse::<u64>()
                .map_err(|_| invalid())?;
            if io::copy(&mut output.by_ref().take(len), &mut file)? != len {
                return Err(invalid());
            }
            let mut end = [0];
            output.read_exact(&mut end)?;
            if end[0] != b'\n' {
                return Err(invalid());
            }
            let mut permissions = file.metadata()?.permissions();
            permissions.set_readonly(true);
            file.set_permissions(permissions)?;
        }
        Ok(())
    })();
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(io::Error::other("git cat-file failed"));
    }
    // Seal children before parents. Modes are a guard against accidental edits,
    // not a substitute for the runtime's write restrictions.
    for path in directories.into_iter().rev() {
        let mut permissions = path.metadata()?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}
