//! Host-only bounded Git/GitHub publication. No model invocation.
use crate::{project::Project, state::RepositoryState, workspace::GitRepository};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::{path::Path, time::Duration};

async fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    let argv: Vec<String> = args.iter().map(|s| (*s).into()).collect();
    let result = crate::preflight::run_command_env(
        &argv,
        root,
        Duration::from_secs(60),
        &[
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_SSH_COMMAND", "ssh -o BatchMode=yes"),
            ("GH_PROMPT_DISABLED", "1"),
            ("GH_NO_UPDATE_NOTIFIER", "1"),
        ],
    )
    .await;
    if result.status != Some(0) || result.error.is_some() {
        return Err(format!(
            "{} failed: {} {}",
            args[0],
            result.error.unwrap_or_default(),
            result.stderr
        ));
    }
    // Output is bounded; never parse potentially truncated remote state.
    if result.stdout.len() >= crate::preflight::MAX_OUTPUT_BYTES {
        return Err("publication response exceeded capture limit".into());
    }
    Ok(result.stdout.trim().to_owned())
}
async fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut argv = vec!["git"];
    argv.extend_from_slice(args);
    command(root, &argv).await
}
fn github_repo(url: &str) -> Result<String, String> {
    let name = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .ok_or("publication supports github.com remotes only")?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let parts: Vec<_> = name.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|p| {
            p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        return Err("invalid GitHub repository identity".into());
    }
    Ok(name.to_owned())
}
async fn ancestor(root: &Path, older: &str, newer: &str) -> Result<(), String> {
    git(root, &["merge-base", "--is-ancestor", older, newer])
        .await
        .map(|_| ())
}
fn mark(
    state: &RepositoryState,
    branch: &str,
    head: &str,
    status: &str,
    detail: Option<&str>,
) -> Result<(), String> {
    state.connection().execute("INSERT INTO publication(branch,head,status,detail) VALUES (?1,?2,?3,?4) ON CONFLICT(branch) DO UPDATE SET head=excluded.head,status=excluded.status,detail=excluded.detail",params![branch,head,status,detail]).map_err(|e|e.to_string())?;
    Ok(())
}
pub(crate) async fn publish_locked(
    project: &Project,
    state: &RepositoryState,
    workspace: &Path,
    branch: &str,
    head: &str,
) -> Result<(), String> {
    if project.config.workspace.strategy != "batch-worktree" {
        return Ok(());
    }
    if !branch.starts_with("batch/") || branch == project.config.base_branch {
        return Err("refusing publication outside a batch branch".into());
    }
    let repository = GitRepository::discover(workspace)?;
    if repository.common_dir != state.paths().common_dir || repository.root != workspace {
        return Err("publication workspace identity mismatch".into());
    }
    if git(workspace, &["branch", "--show-current"]).await? != branch
        || git(workspace, &["rev-parse", "HEAD"]).await? != head
        || !git(
            workspace,
            &["status", "--porcelain=v1", "--untracked-files=all"],
        )
        .await?
        .is_empty()
    {
        return Err("publication requires exact clean batch HEAD".into());
    }
    let base = format!("refs/heads/{}", project.config.base_branch);
    let base_head = git(workspace, &["rev-parse", "--verify", &base]).await?;
    let ahead = git(workspace, &["rev-list", head, "--not", &base_head]).await?;
    // Every commit outside integrated base must have actual native verified evidence.
    for commit in ahead.lines() {
        let verified:bool=state.connection().query_row("SELECT EXISTS(SELECT 1 FROM validation_evidence v JOIN executions e ON e.id=v.execution_id JOIN workspaces w ON w.id=e.workspace_id WHERE v.code_head=?1 AND v.exit_code=0 AND e.status='validated' AND w.branch=?2)",params![commit,branch],|r|r.get(0)).map_err(|e|e.to_string())?;
        if !verified {
            return Err(format!("unvalidated commit {commit}; refusing push"));
        }
    }
    let pending: Option<(String, String)> = state
        .connection()
        .query_row(
            "SELECT head,status FROM publication WHERE branch=?1",
            [branch],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if pending
        .as_ref()
        .is_some_and(|(h, s)| s == "pending" && h != head)
    {
        return Err("another publication HEAD is pending; reconcile first".into());
    }
    mark(state, branch, head, "pending", None)?;
    let result:Result<String,String>=async {
        let remote=&project.config.remote;
        let fetch=git(workspace,&["remote","get-url","--all",remote]).await?;
        let push=git(workspace,&["remote","get-url","--push","--all",remote]).await?;
        let repo=github_repo(&fetch)?;
        if github_repo(&push)?!=repo {return Err("fetch/push GitHub identities differ".into());}
        let reference=format!("refs/heads/{branch}");
        let observed=git(workspace,&["ls-remote","--heads",remote,&reference]).await?;
        if !observed.is_empty(){
            let (remote_head,remote_ref)=observed.split_once('\t').ok_or("malformed remote branch observation")?;
            if remote_ref!=reference {return Err("unexpected remote ref".into());}
            ancestor(workspace,remote_head,head).await?;
        }
        if git(workspace,&["rev-parse","HEAD"]).await?!=head || !git(workspace,&["status","--porcelain=v1","--untracked-files=all"]).await?.is_empty() {return Err("batch HEAD changed before push".into());}
        let refspec=format!("{head}:{reference}");
        // A non-force push is safe to retry after an ambiguous response.
        git(workspace,&["-c","push.followTags=false","push",remote,&refspec]).await?;
        let observed=git(workspace,&["ls-remote","--heads",remote,&reference]).await?;
        if observed!=format!("{head}\t{reference}") {return Err("remote HEAD not confirmed".into());}
        if ahead.is_empty(){return Ok("branch published; PR deferred until validated commit".to_owned());}
        let owner=repo.split('/').next().ok_or("invalid repository")?;
        let fields="number,state,isDraft,headRefName,headRefOid,baseRefName,isCrossRepository,headRepositoryOwner";
        let lookup=|| async {
            let raw=command(workspace,&["gh","pr","list","--repo",&repo,"--head",branch,"--state","all","--limit","20","--json",fields]).await?;
            serde_json::from_str::<Vec<Value>>(&raw).map_err(|e|format!("invalid PR list: {e}"))
        };
        let mut prs=lookup().await?;
        if prs.len()>=20{return Err("PR lookup reached its limit; owner review required".into());}
        if prs.is_empty() {
            // If creation is ambiguous, leave pending; publish-only queries again.
            command(workspace,&["gh","pr","create","--repo",&repo,"--head",branch,"--base",&project.config.base_branch,"--draft","--title",&format!("Batch {branch}"),"--body","Host-published validated batch; human review required."]).await?;
            prs=lookup().await?;
        }
        if prs.len()!=1 {return Err("ambiguous PR identity; owner review required".into());}
        let pr=&prs[0];
        if pr["state"]!="OPEN" || pr["isDraft"]!=true || pr["headRefName"]!=branch || pr["headRefOid"]!=head || pr["baseRefName"]!=project.config.base_branch || pr["isCrossRepository"]!=false || pr["headRepositoryOwner"]["login"].as_str()!=Some(owner) {return Err("conflicting PR identity/state; owner review required".into());}
        let number=pr["number"].as_u64().ok_or("missing PR number")?;
        Ok(format!("PR #{number}"))
    }.await;
    match result {
        Ok(detail) => mark(state, branch, head, "published", Some(&detail)),
        Err(error) => {
            mark(state, branch, head, "pending", Some(&error))?;
            Err(format!("publication pending; retry publish-only: {error}"))
        }
    }
}
pub async fn publish_task(root: &Path, task_id: &str) -> Result<(), String> {
    let project = Project::load(root)?;
    if project.config.workspace.strategy != "batch-worktree" {
        return Err("publish-only requires batch-worktree mode".into());
    }
    let task = project
        .tasks
        .iter()
        .find(|t| t.metadata.id == task_id)
        .ok_or("unknown task")?;
    let _lock = RepositoryState::lock_repository(&project.root).map_err(|e| e.to_string())?;
    let state = RepositoryState::open(&project.root).map_err(|e| e.to_string())?;
    let repository = GitRepository::discover(&project.root)?;
    let prefix = task
        .metadata
        .id
        .split('-')
        .next()
        .ok_or("invalid task")?
        .to_ascii_lowercase();
    let branch = format!("batch/{prefix}");
    let checkout = repository.common_dir.parent().ok_or("missing checkout")?;
    let mut sibling = checkout
        .file_name()
        .ok_or("missing checkout name")?
        .to_os_string();
    sibling.push("-worktrees");
    let path = checkout
        .with_file_name(sibling)
        .join(prefix)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let head = git(&path, &["rev-parse", "HEAD"]).await?;
    publish_locked(&project, &state, &path, &branch, &head).await
}
