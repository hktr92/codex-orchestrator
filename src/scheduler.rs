//! Deterministic task graph, read-only dependency evidence and single-task planning.

use crate::{
    project::{Project, TaskSpec},
    validation::policy_digest,
};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskGraph {
    ids: Vec<String>,
    dependencies: BTreeMap<String, Vec<String>>,
}

impl TaskGraph {
    pub fn from_tasks(tasks: &[TaskSpec]) -> Result<Self, String> {
        let mut dependencies = BTreeMap::new();
        for task in tasks {
            dependencies.insert(task.metadata.id.clone(), task.metadata.depends_on.clone());
        }
        for (id, deps) in &dependencies {
            for dep in deps {
                if !dependencies.contains_key(dep) {
                    return Err(format!("{id} has unknown dependency {dep}"));
                }
            }
        }
        let mut graph = Self {
            ids: dependencies.keys().cloned().collect(),
            dependencies,
        };
        graph.ids.sort();
        let mut done = BTreeSet::new();
        let mut active = Vec::new();
        for id in &graph.ids {
            graph.visit(id, &mut done, &mut active)?;
        }
        Ok(graph)
    }
    fn visit(
        &self,
        id: &str,
        done: &mut BTreeSet<String>,
        active: &mut Vec<String>,
    ) -> Result<(), String> {
        if done.contains(id) {
            return Ok(());
        }
        if let Some(position) = active.iter().position(|entry| entry == id) {
            let mut cycle = active[position..].to_vec();
            cycle.push(id.to_owned());
            return Err(format!("dependency cycle: {}", cycle.join(" -> ")));
        }
        active.push(id.to_owned());
        if let Some(deps) = self.dependencies.get(id) {
            for dep in deps {
                self.visit(dep, done, active)?;
            }
        }
        active.pop();
        done.insert(id.to_owned());
        Ok(())
    }
    pub fn dependencies(&self, id: &str) -> Option<&[String]> {
        self.dependencies.get(id).map(Vec::as_slice)
    }
    pub fn ids(&self) -> &[String] {
        &self.ids
    }
}

#[derive(Clone, Debug, Default)]
pub struct Readiness {
    pub target_ref: String,
    pub target_head: String,
    pub spec: String,
    pub policy: String,
    pub revision_required: bool,
    pub eligible: bool,
    pub validated: bool,
    pub blocked_reasons: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct TaskPlan {
    pub tasks: BTreeMap<String, Readiness>,
    pub eligible_ids: Vec<String>,
    pub next: Option<String>,
    pub all_done: bool,
}

#[derive(Debug)]
struct EvidenceRow {
    status: String,
    code_head: String,
    policy_revision: String,
    exit_code: Option<i64>,
    evidence: String,
}
#[derive(Deserialize)]
struct Evidence {
    schema_version: u32,
    task_id: String,
    spec_sha256: String,
    validation_policy_sha256: String,
    commit_head: String,
}

/// A read-only view over the existing runner database. An absent database is an empty state.
pub struct EvidenceStore {
    connection: Option<Connection>,
    legacy_pending: bool,
    legacy_tasks: BTreeSet<String>,
}
impl EvidenceStore {
    pub fn open(repository: &Path) -> Result<Self, String> {
        let common = git_text(
            repository,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let dir = PathBuf::from(common).join("orchestrator-task-state");
        let db = dir.join("runtime.sqlite3");
        let legacy = dir.join("usage.sqlite3");
        let mut legacy_pending = legacy.is_file();
        let mut legacy_tasks = BTreeSet::new();
        if !db.exists() {
            return Ok(Self {
                connection: None,
                legacy_pending,
                legacy_tasks,
            });
        }
        let connection = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| format!("open runner state read-only: {error}"))?;
        let exists:bool=connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_imports')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        if exists {
            let mut statement = connection
                .prepare("SELECT source_identity,source_sha256,rows_json FROM legacy_imports")
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (source, sha, raw) = row.map_err(|e| e.to_string())?;
                if legacy.is_file()
                    && legacy
                        .canonicalize()
                        .map_err(|e| e.to_string())?
                        .to_string_lossy()
                        == source
                {
                    use sha2::Digest;
                    let actual = format!(
                        "{:x}",
                        sha2::Sha256::digest(std::fs::read(&legacy).map_err(|e| e.to_string())?)
                    );
                    legacy_pending = actual != sha;
                }
                let value: serde_json::Value =
                    serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                for row in value["verified"].as_array().into_iter().flatten() {
                    if let Some(task) = row["task"].as_str() {
                        legacy_tasks.insert(task.to_owned());
                    }
                }
            }
        }
        Ok(Self {
            connection: Some(connection),
            legacy_pending,
            legacy_tasks,
        })
    }
    fn evidence(&self, id: &str) -> Result<Vec<EvidenceRow>, String> {
        let Some(connection) = &self.connection else {
            return Ok(Vec::new());
        };
        let mut statement = connection.prepare("SELECT e.status, v.code_head, v.policy_revision, v.exit_code, CAST(v.evidence AS TEXT) FROM validation_evidence v JOIN executions e ON e.id=v.execution_id JOIN task_revisions r ON r.id=v.task_revision_id WHERE r.task_id=?1 ORDER BY v.created_at DESC")
            .map_err(|error| format!("read validation evidence: {error}"))?;
        let rows = statement
            .query_map([id], |row| {
                Ok(EvidenceRow {
                    status: row.get(0)?,
                    code_head: row.get(1)?,
                    policy_revision: row.get(2)?,
                    exit_code: row.get(3)?,
                    evidence: row.get(4)?,
                })
            })
            .map_err(|error| format!("query validation evidence: {error}"))?;
        let mut result = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read validation evidence row: {error}"))?;
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='historical_evidence')",
            [], |row| row.get(0),
        ).map_err(|error| error.to_string())?;
        if exists {
            let mut statement = connection.prepare(
                "SELECT code_head,policy_revision,evidence FROM historical_evidence WHERE task_id=?1"
            ).map_err(|error| error.to_string())?;
            let historical = statement
                .query_map([id], |row| {
                    Ok(EvidenceRow {
                        status: "validated".into(),
                        code_head: row.get(0)?,
                        policy_revision: row.get(1)?,
                        exit_code: Some(0),
                        evidence: row.get(2)?,
                    })
                })
                .map_err(|error| error.to_string())?;
            result.extend(
                historical
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?,
            );
        }
        Ok(result)
    }
    fn unresolved(&self, id: &str) -> Result<Vec<String>, String> {
        let Some(connection) = &self.connection else {
            return Ok(Vec::new());
        };
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let sql = "SELECT DISTINCT e.status FROM executions e JOIN task_revisions r ON r.id=e.task_revision_id WHERE r.task_id=?1 AND e.status IN ('running','unknown','interrupted','agent_succeeded','validation_failed','queued') AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id) ORDER BY e.status";
        let sql = if version < 8 {
            sql.replace(
                " AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id)",
                "",
            )
        } else {
            sql.to_owned()
        };
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| format!("read unresolved executions: {error}"))?;
        let rows = statement
            .query_map([id], |row| row.get::<_, String>(0))
            .map_err(|error| format!("query unresolved executions: {error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read unresolved execution row: {error}"))
    }
    fn unresolved_workspace(&self, path: &Path) -> Result<Vec<String>, String> {
        let Some(connection) = &self.connection else {
            return Ok(Vec::new());
        };
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let sql = "SELECT DISTINCT e.status FROM executions e JOIN workspaces w ON w.id=e.workspace_id WHERE w.path=?1 AND e.status IN ('running','unknown','interrupted','agent_succeeded','validation_failed','queued') AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id) ORDER BY e.status";
        let sql = if version < 8 {
            sql.replace(
                " AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id)",
                "",
            )
        } else {
            sql.to_owned()
        };
        let mut statement = connection
            .prepare(&sql)
            .map_err(|error| format!("read unresolved workspace executions: {error}"))?;
        let rows = statement
            .query_map([path.to_string_lossy().as_ref()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|error| format!("query unresolved workspace executions: {error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read unresolved workspace execution row: {error}"))
    }
    fn publication_pending(&self, branch: &str) -> Result<bool, String> {
        let Some(connection) = &self.connection else {
            return Ok(false);
        };
        let exists:bool=connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='publication')",[],|r|r.get(0)).map_err(|e|e.to_string())?;
        if !exists {
            return Ok(false);
        }
        connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM publication WHERE branch=?1 AND status='pending')",
                [branch],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }
    pub fn is_empty(&self) -> bool {
        self.connection.is_none()
    }
}

pub fn plan(
    project: &Project,
    repository: &Path,
    target_branch: Option<&str>,
    store: &EvidenceStore,
) -> Result<TaskPlan, String> {
    let graph = TaskGraph::from_tasks(&project.tasks)?;
    let mut readiness = BTreeMap::new();
    for task in &project.tasks {
        let item = evaluate_task(project, task, repository, target_branch, store)?;
        readiness.insert(task.metadata.id.clone(), item);
    }
    let eligible_ids = graph
        .ids()
        .iter()
        .filter(|id| {
            readiness
                .get(*id)
                .is_some_and(|r| r.eligible && !r.validated)
        })
        .cloned()
        .collect::<Vec<_>>();
    let all_done = readiness.values().all(|r| {
        r.validated
            && !r.blocked_reasons.iter().any(|reason| {
                reason.contains("unresolved execution status")
                    || reason.contains("publication pending")
                    || reason.contains("legacy state not imported")
            })
    });
    let next = eligible_ids.first().cloned();
    Ok(TaskPlan {
        tasks: readiness,
        eligible_ids,
        next,
        all_done,
    })
}

pub fn require_ready(
    project: &Project,
    task_id: &str,
    repository: &Path,
    target_branch: Option<&str>,
    store: &EvidenceStore,
) -> Result<(), String> {
    TaskGraph::from_tasks(&project.tasks)?;
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == task_id)
        .ok_or_else(|| format!("selected task {task_id} was not found"))?;
    let status = evaluate_task(project, task, repository, target_branch, store)?;
    if status
        .blocked_reasons
        .iter()
        .any(|reason| reason.contains("unresolved execution status"))
    {
        return Err(format!(
            "task {task_id} has an unresolved execution; refusing an automatic replay"
        ));
    }
    if !status.eligible {
        return Err(format!(
            "task {task_id} is not ready: {}",
            status.blocked_reasons.join("; ")
        ));
    }
    Ok(())
}

fn evaluate_task(
    project: &Project,
    task: &TaskSpec,
    repository: &Path,
    target_branch: Option<&str>,
    store: &EvidenceStore,
) -> Result<Readiness, String> {
    let effective = project.effective(task, None, None)?;
    let policy = policy_digest(
        &project.root,
        &effective.validation,
        project.config.runtime.command_timeout_seconds,
    )?;
    let mut target_ref = intended_ref(project, task, repository, target_branch)?;
    let mut target = resolve_ref(repository, &target_ref)?;
    let mut validated = has_valid_evidence(project, task, repository, &target, store, false)?;
    if !validated
        && target_branch.is_none()
        && project.config.workspace.strategy == "batch-worktree"
    {
        let base_ref = format!("refs/heads/{}", project.config.base_branch);
        let base = resolve_ref(repository, &base_ref)?;
        if is_ancestor(repository, &target, &base)?
            && has_valid_evidence(project, task, repository, &base, store, false)?
        {
            target = base;
            target_ref = base_ref;
            validated = true;
        }
    }
    let mut stale = false;
    let mut result = Readiness {
        eligible: true,
        validated,
        target_ref: target_ref.clone(),
        target_head: target.clone(),
        spec: task.sha256.clone(),
        policy: policy.clone(),
        revision_required: false,
        blocked_reasons: Vec::new(),
    };
    for status in store.unresolved(&task.metadata.id)? {
        result.eligible = false;
        result
            .blocked_reasons
            .push(format!("unresolved execution status {status}"));
    }
    let workspace_path = planned_workspace_path(project, task, repository);
    for status in store.unresolved_workspace(&workspace_path)? {
        result.eligible = false;
        result.blocked_reasons.push(format!(
            "intended workspace has unresolved execution status {status}"
        ));
    }
    if project.config.workspace.strategy == "batch-worktree" {
        let branch = format!("batch/{}", task.metadata.batch_key().to_ascii_lowercase());
        if store.publication_pending(&branch)? {
            result.eligible = false;
            result
                .blocked_reasons
                .push("batch publication pending; use publish-only".into());
        }
    }
    let mut observed = BTreeSet::new();
    for row in store.evidence(&task.metadata.id)? {
        if row.status != "validated" {
            observed.insert(format!("evidence has non-success state {}", row.status));
            continue;
        }
        if row.exit_code != Some(0) {
            observed.insert("validation evidence has unknown or failing exit code".into());
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Evidence>(&row.evidence) else {
            observed.insert("unknown evidence format".into());
            continue;
        };
        if ev.schema_version != 2 || ev.task_id != task.metadata.id {
            observed.insert("unknown or historical evidence requires explicit revalidation".into());
            continue;
        }
        if ev.spec_sha256 != task.sha256 {
            stale = true;
            observed.insert(format!(
                "stale task specification evidence {} -> {}",
                ev.spec_sha256, task.sha256
            ));
            continue;
        }
        if ev.validation_policy_sha256 != policy || row.policy_revision != policy {
            stale = true;
            observed.insert(format!(
                "stale validation policy evidence {} -> {}",
                ev.validation_policy_sha256, policy
            ));
            continue;
        }
        if ev.commit_head != row.code_head {
            observed.insert("evidence commit does not match stored tested commit".into());
            continue;
        }
        if !commit_exists(repository, &ev.commit_head)? {
            observed.insert("tested commit is missing or unreadable".into());
            continue;
        }
        if !is_ancestor(repository, &ev.commit_head, &target)? {
            observed.insert(format!("tested commit is not an ancestor of {target_ref}"));
            continue;
        }
    }
    if !validated {
        result.blocked_reasons.extend(observed);
    }
    if store.legacy_pending {
        result.eligible = false;
        result.blocked_reasons.push(
            "legacy state not imported or changed since import; reconcile before Rust execution"
                .into(),
        );
    }
    if !result.validated && store.legacy_tasks.contains(&task.metadata.id) {
        result.eligible = false;
        result
            .blocked_reasons
            .push("historical verified row requires explicit revalidate-legacy".into());
    }
    if result.validated {
        result.eligible = false;
        result
            .blocked_reasons
            .push("already validated in intended ref".into());
    }
    for dependency in &task.metadata.depends_on {
        let dep = project
            .tasks
            .iter()
            .find(|candidate| candidate.metadata.id == *dependency)
            .ok_or_else(|| format!("unknown dependency {dependency}"))?;
        let cross_batch = task.metadata.batch_key() != dep.metadata.batch_key();
        if !has_valid_evidence(project, dep, repository, &target, store, cross_batch)? {
            result.eligible = false;
            result.blocked_reasons.push(format!("dependency {dependency} lacks current successful evidence reachable from {target_ref}"));
        }
    }
    if result.eligible
        && stale
        && !validated
        && let Some(c) = &store.connection
    {
        let version: i64 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let approved=version>=9 && c.query_row("SELECT EXISTS(SELECT 1 FROM revision_admissions WHERE task=?1 AND spec=?2 AND policy=?3 AND head=?4)",rusqlite::params![task.metadata.id,task.sha256,policy,target],|r|r.get::<_,bool>(0)).map_err(|e|e.to_string())?;
        if !approved {
            result.revision_required = true;
            result.eligible = false;
            result
                .blocked_reasons
                .push("revision requires owner admission".into());
        }
    }
    Ok(result)
}

fn planned_workspace_path(project: &Project, task: &TaskSpec, repository: &Path) -> PathBuf {
    if project.config.workspace.strategy != "batch-worktree" {
        return repository.to_path_buf();
    }
    let prefix = task.metadata.batch_key().to_ascii_lowercase();
    let Ok(repo) = crate::workspace::GitRepository::discover(repository) else {
        return repository.to_path_buf();
    };
    let checkout = repo.common_dir.parent().unwrap_or(repository);
    let name = checkout.file_name().unwrap_or_default();
    let mut sibling = name.to_os_string();
    sibling.push("-worktrees");
    checkout.with_file_name(sibling).join(prefix)
}

fn intended_ref(
    project: &Project,
    task: &TaskSpec,
    repository: &Path,
    target_branch: Option<&str>,
) -> Result<String, String> {
    if let Some(branch) = target_branch.filter(|branch| !branch.is_empty()) {
        return Ok(format!("refs/heads/{branch}"));
    }
    if project.config.workspace.strategy == "batch-worktree" {
        let prefix = task.metadata.batch_key().to_ascii_lowercase();
        let batch = format!("refs/heads/batch/{prefix}");
        match resolve_ref(repository, &batch) {
            Ok(_) => return Ok(batch),
            Err(error) if error.contains("missing ref") => {}
            Err(error) => return Err(error),
        }
    } else {
        let branch = git_text(repository, &["branch", "--show-current"])?;
        if !branch.is_empty() {
            return Ok(format!("refs/heads/{branch}"));
        }
    }
    Ok(format!("refs/heads/{}", project.config.base_branch))
}

fn has_valid_evidence(
    project: &Project,
    task: &TaskSpec,
    repository: &Path,
    target: &str,
    store: &EvidenceStore,
    cross_batch: bool,
) -> Result<bool, String> {
    has_valid_evidence_inner(
        project,
        task,
        repository,
        target,
        store,
        cross_batch,
        &mut BTreeSet::new(),
    )
}

fn has_valid_evidence_inner(
    project: &Project,
    task: &TaskSpec,
    repository: &Path,
    target: &str,
    store: &EvidenceStore,
    cross_batch: bool,
    visiting: &mut BTreeSet<String>,
) -> Result<bool, String> {
    if !visiting.insert(task.metadata.id.clone()) {
        return Err(format!(
            "dependency cycle reached while checking {}",
            task.metadata.id
        ));
    }
    if store.legacy_pending {
        visiting.remove(&task.metadata.id);
        return Ok(false);
    }
    if !store.unresolved(&task.metadata.id)?.is_empty()
        || !store
            .unresolved_workspace(&planned_workspace_path(project, task, repository))?
            .is_empty()
    {
        visiting.remove(&task.metadata.id);
        return Ok(false);
    }
    let effective = project.effective(task, None, None)?;
    let policy = policy_digest(
        &project.root,
        &effective.validation,
        project.config.runtime.command_timeout_seconds,
    )?;
    for row in store.evidence(&task.metadata.id)? {
        if row.status != "validated" {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Evidence>(&row.evidence) else {
            continue;
        };
        if ev.schema_version != 2
            || ev.task_id != task.metadata.id
            || ev.spec_sha256 != task.sha256
            || ev.validation_policy_sha256 != policy
            || row.policy_revision != policy
            || row.exit_code != Some(0)
            || ev.commit_head != row.code_head
        {
            continue;
        }
        if !commit_exists(repository, &ev.commit_head)?
            || !is_ancestor(repository, &ev.commit_head, target)?
        {
            continue;
        }
        if cross_batch {
            let base_ref = format!("refs/heads/{}", project.config.base_branch);
            let remote_ref = format!(
                "refs/remotes/{}/{}",
                project.config.remote, project.config.base_branch
            );
            let integrated = [base_ref.as_str(), remote_ref.as_str()].iter().try_fold(
                false,
                |found, reference| {
                    if found {
                        return Ok(true);
                    }
                    match resolve_ref(repository, reference) {
                        Ok(head) => Ok(is_ancestor(repository, &ev.commit_head, &head)?),
                        Err(error) if error.contains("missing ref") => Ok(false),
                        Err(error) => Err(error),
                    }
                },
            )?;
            if !integrated {
                continue;
            }
        }
        let mut dependencies_valid = true;
        for dependency in &task.metadata.depends_on {
            let dep = project
                .tasks
                .iter()
                .find(|candidate| candidate.metadata.id == *dependency)
                .ok_or_else(|| format!("unknown dependency {dependency}"))?;
            let cross = task.metadata.batch_key() != dep.metadata.batch_key();
            if !has_valid_evidence_inner(project, dep, repository, target, store, cross, visiting)?
            {
                dependencies_valid = false;
                break;
            }
        }
        if dependencies_valid {
            visiting.remove(&task.metadata.id);
            return Ok(true);
        }
    }
    visiting.remove(&task.metadata.id);
    Ok(false)
}

fn git_output(root: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|error| format!("spawn git {}: {error}", args.join(" ")))
}
fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_output(root, args)?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|_| "git returned non-UTF-8 output".into())
}
fn resolve_ref(root: &Path, reference: &str) -> Result<String, String> {
    let output = git_output(
        root,
        &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
    )?;
    if !output.status.success() {
        return Err(format!(
            "missing ref {reference}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|_| format!("unreadable ref {reference}"))
}
fn commit_exists(root: &Path, commit: &str) -> Result<bool, String> {
    let output = git_output(root, &["cat-file", "-e", &format!("{commit}^{{commit}}")])?;
    Ok(output.status.success())
}
fn is_ancestor(root: &Path, commit: &str, descendant: &str) -> Result<bool, String> {
    let output = git_output(root, &["merge-base", "--is-ancestor", commit, descendant])?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "git ancestry check failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}

pub fn admit_revision(
    root: &Path,
    task: &str,
    spec: &str,
    policy: &str,
    head: &str,
) -> Result<(), String> {
    let project = Project::load(root)?;
    let _lock =
        crate::state::RepositoryState::lock_repository(&project.root).map_err(|e| e.to_string())?;
    let store = EvidenceStore::open(&project.root)?;
    let plan = plan(&project, &project.root, None, &store)?;
    let r = plan.tasks.get(task).ok_or("unknown task")?;
    if !r.revision_required || r.spec != spec || r.policy != policy || r.target_head != head {
        return Err("no matching pending revision at this exact HEAD".into());
    }
    let state = crate::state::RepositoryState::open(&project.root).map_err(|e| e.to_string())?;
    state
        .connection()
        .execute(
            "INSERT INTO revision_admissions VALUES(?1,?2,?3,?4)",
            [task, spec, policy, head],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Repo(PathBuf);
    impl Repo {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "b2-scheduler-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
        fn git(&self, args: &[&str]) -> String {
            let output = Command::new("git")
                .arg("-C")
                .arg(&self.0)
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
        fn init(&self) {
            self.git(&["init", "-b", "main"]);
            self.git(&["config", "user.name", "Fixture"]);
            self.git(&["config", "user.email", "fixture@example.invalid"]);
            fs::write(self.0.join("tracked"), "base\n").unwrap();
            self.git(&["add", "tracked"]);
            self.git(&["commit", "-m", "base"]);
        }
    }
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn graph_orders_ties_and_reports_arbitrary_cycle_path() {
        fn task(id: &str, deps: &[&str]) -> TaskSpec {
            TaskSpec {
                metadata: crate::project::TaskMetadata {
                    id: id.into(),
                    batch: None,
                    targets: None,
                    context: vec![],
                    acceptance: vec![],
                    codex: crate::project::TaskCodex {
                        model: None,
                        effort: None,
                    },
                    depends_on: deps.iter().map(|s| s.to_string()).collect(),
                    preflight: vec![],
                    validation: vec![vec!["true".into()]],
                },
                path: PathBuf::new(),
                bytes: vec![],
                sha256: String::new(),
            }
        }
        let diamond = vec![
            task("B1-0004", &["B1-0002", "B1-0003"]),
            task("B1-0003", &["B1-0001"]),
            task("B1-0002", &["B1-0001"]),
            task("B1-0001", &[]),
        ];
        let graph = TaskGraph::from_tasks(&diamond).unwrap();
        assert_eq!(graph.ids(), &["B1-0001", "B1-0002", "B1-0003", "B1-0004"]);
        let cycle = vec![
            task("B1-0001", &["B1-0002"]),
            task("B1-0002", &["B1-0003"]),
            task("B1-0003", &["B1-0001"]),
        ];
        assert!(
            TaskGraph::from_tasks(&cycle)
                .unwrap_err()
                .contains("B1-0001 -> B1-0002 -> B1-0003 -> B1-0001")
        );
    }

    #[test]
    fn git_checks_distinguish_missing_refs_from_non_ancestry() {
        let repo = Repo::new();
        repo.init();
        let base = repo.git(&["rev-parse", "HEAD"]);
        assert!(
            resolve_ref(&repo.0, "refs/heads/not-created")
                .unwrap_err()
                .contains("missing ref")
        );
        repo.git(&["checkout", "-b", "side"]);
        fs::write(repo.0.join("tracked"), "side\n").unwrap();
        repo.git(&["commit", "-am", "side"]);
        let side = repo.git(&["rev-parse", "HEAD"]);
        assert!(!is_ancestor(&repo.0, &side, &base).unwrap());
        assert!(is_ancestor(&repo.0, &base, &side).unwrap());
        assert!(!commit_exists(&repo.0, "deadbeef").unwrap());
    }

    #[test]
    fn missing_state_read_is_empty_and_does_not_create_runner_files() {
        let repo = Repo::new();
        repo.init();
        let state_dir = repo.0.join(".git/orchestrator-task-state");
        let state = EvidenceStore::open(&repo.0).unwrap();
        assert!(state.is_empty());
        assert!(!state_dir.exists());
    }
}
