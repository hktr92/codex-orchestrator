//! Read-only repository inventory. Discovery never initializes or updates a checkout.
use crate::workspace::{GitRepository, git_text};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "discovery", rename_all = "lowercase", deny_unknown_fields)]
pub enum Repositories {
    Explicit { members: BTreeMap<String, Member> },
    Submodules { include: Vec<String> },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Checkout {
    pub path: PathBuf,
    pub head: String,
    pub gitlink: Option<String>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn checkout(path: &Path) -> Result<GitRepository, String> {
    let repo = GitRepository::discover(path)?;
    if repo.root != path.canonicalize().map_err(|e| e.to_string())? {
        return Err(format!("{} is not a Git checkout root", path.display()));
    }
    Ok(repo)
}

impl Repositories {
    pub fn discover(&self, root: &Path) -> Result<BTreeMap<String, Checkout>, String> {
        let mut inventory = BTreeMap::<String, Checkout>::new();
        let mut identities = BTreeSet::new();
        let mut add = |name: &str, path: PathBuf, gitlink: Option<String>| -> Result<(), String> {
            if !valid_name(name) {
                return Err(format!("invalid repository name {name:?}"));
            }
            let repo = checkout(&path).map_err(|e| format!("repository {name}: {e}"))?;
            if !identities.insert(repo.common_dir) {
                return Err(format!("duplicate Git repository for {name}"));
            }
            if inventory.values().any(|other| {
                repo.root.starts_with(&other.path) || other.path.starts_with(&repo.root)
            }) {
                return Err(format!("overlapping repository roots for {name}"));
            }
            let head = git_text(&repo.root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
            inventory.insert(
                name.into(),
                Checkout {
                    path: repo.root,
                    head,
                    gitlink,
                },
            );
            Ok(())
        };
        match self {
            Self::Explicit { members } => {
                for (name, member) in members {
                    if member.path.is_absolute() || member.path.as_os_str().is_empty() {
                        return Err(format!("expected relative repository path for {name}"));
                    }
                    add(name, root.join(&member.path), None)?;
                }
            }
            Self::Submodules { include } => {
                checkout(root)?;
                let parent = git_text(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
                for name in include {
                    // Only direct, literal gitlinks in the committed tree are eligible.
                    if !valid_name(name) {
                        return Err(format!("invalid submodule name {name:?}"));
                    }
                    let row = git_text(
                        root,
                        &["--literal-pathspecs", "ls-tree", &parent, "--", name],
                    )?;
                    let pin = row
                        .strip_prefix("160000 commit ")
                        .and_then(|s| s.split_once('\t'))
                        .filter(|(_, path)| *path == name)
                        .ok_or_else(|| format!("{name} is not a committed gitlink"))?
                        .0;
                    let path = root.join(name);
                    if path.is_symlink() {
                        return Err(format!("symlink submodule {name}"));
                    }
                    add(name, path, Some(pin.into()))?;
                }
            }
        }
        if inventory.is_empty() {
            return Err("empty repository inventory".into());
        }
        Ok(inventory)
    }
}

/// An omitted target list means root only in a legacy single-repository project.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub targets: Vec<String>,
    pub context: Vec<String>,
}
impl Scope {
    pub fn resolve(
        task: &crate::project::TaskMetadata,
        inventory: Option<&BTreeMap<String, Checkout>>,
    ) -> Result<Self, String> {
        let targets = match &task.targets {
            Some(names) if !names.is_empty() => names.clone(),
            None if inventory.is_none() => vec!["root".into()],
            _ => return Err(format!("{} requires nonempty targets", task.id)),
        };
        let mut seen = BTreeSet::new();
        for name in targets.iter().chain(&task.context) {
            if !inventory.map_or_else(|| name == "root", |repos| repos.contains_key(name)) {
                return Err(format!("{} references unknown repository {name}", task.id));
            }
            if !seen.insert(name) {
                return Err(format!("{} repeats repository {name} in scope", task.id));
            }
        }
        Ok(Self {
            targets,
            context: task.context.clone(),
        })
    }
}
