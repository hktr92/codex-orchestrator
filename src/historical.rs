//! Explicit revalidation of imported Python prerequisites. No synthetic agent executions.
use crate::{project::Project, state::RepositoryState, validation::policy_digest};
use std::{path::Path, process::Command, time::Duration};

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(output.stdout)
}
fn text(root: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8(git(root, args)?)
        .map_err(|e| e.to_string())?
        .trim()
        .to_owned())
}
fn sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub async fn revalidate(
    root: &Path,
    task_id: &str,
    legacy_head: &str,
    owner: &str,
) -> Result<String, String> {
    if !sha(legacy_head) || owner.trim().is_empty() {
        return Err("require exact legacy commit and nonempty owner attribution".into());
    }
    let project = Project::load(root)?;
    let _lock = RepositoryState::lock_repository(&project.root).map_err(|e| e.to_string())?;
    let state = RepositoryState::open(&project.root).map_err(|e| e.to_string())?;
    let task = project
        .tasks
        .iter()
        .find(|t| t.metadata.id == task_id)
        .ok_or("unknown task")?;
    let imports = state.legacy_imports().map_err(|e| e.to_string())?;
    let source = imports
        .iter()
        .find(|entry| {
            entry.rows["verified"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| {
                    r["task"].as_str() == Some(task_id) && r["head"].as_str() == Some(legacy_head)
                })
            })
        })
        .ok_or("no matching imported verified row")?;
    let row = source.rows["verified"]
        .as_array()
        .and_then(|rows| {
            rows.iter().find(|r| {
                r["task"].as_str() == Some(task_id) && r["head"].as_str() == Some(legacy_head)
            })
        })
        .ok_or("missing source row")?;
    let base_ref = format!("refs/heads/{}", project.config.base_branch);
    let head = text(&project.root, &["rev-parse", "--verify", &base_ref])?;
    if text(&project.root, &["rev-parse", "HEAD"])? != head
        || text(&project.root, &["branch", "--show-current"])? != project.config.base_branch
        || !git(
            &project.root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?
        .is_empty()
    {
        return Err("revalidate from clean configured base checkout".into());
    }
    git(
        &project.root,
        &["merge-base", "--is-ancestor", legacy_head, &head],
    )?;
    let relative = task
        .path
        .strip_prefix(&project.root)
        .map_err(|e| e.to_string())?
        .to_str()
        .ok_or("non-UTF8 spec path")?;
    if git(
        &project.root,
        &["show", &format!("{legacy_head}:{relative}")],
    )? != task.bytes
    {
        return Err("historical task spec differs; cannot revalidate automatically".into());
    }
    let effective = project.effective(task, None, None)?;
    let seconds = project.config.runtime.command_timeout_seconds;
    let digest = policy_digest(&project.root, &effective.validation, seconds)?;
    // Unique private worktree; removal is non-forced and only attempted if clean.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let path = std::env::temp_dir().join(format!("orch-revalidate-{}-{stamp}", std::process::id()));
    let name = path.to_str().ok_or("non-UTF8 temp path")?;
    git(&project.root, &["worktree", "add", "--detach", name, &head])?;
    let result = async {
        if std::fs::read(path.join(relative)).map_err(|e|e.to_string())? != task.bytes ||
            policy_digest(&path,&effective.validation,seconds)? != digest {
            return Err("isolated spec or policy differs".into());
        }
        let mut commands = Vec::new();
        let offset=effective.validation.len()-task.metadata.acceptance.len();
        for (i,argv) in effective.validation.iter().enumerate() {
            task.metadata.verify_oracles(&path)?;
            let report = crate::preflight::run_command(argv,&path,Duration::from_secs(seconds)).await;
            if i>=offset && let Some(expected)=&task.metadata.acceptance[i-offset].expected_stdout && report.stdout!=*expected{return Err("historical acceptance output mismatch".into());}
            task.metadata.verify_oracles(&path)?;
            if report.status != Some(0) || report.error.is_some() {
                return Err(format!("historical validation failed: {report:?}"));
            }
            commands.push(serde_json::json!({"argv":argv,"exit_code":report.status,"duration_ms":report.duration.as_millis()}));
            if text(&path,&["rev-parse","HEAD"])? != head || !git(&path,&["status","--porcelain=v1","-z","--untracked-files=all"])?.is_empty() || policy_digest(&path,&effective.validation,seconds)? != digest {
                return Err("historical validator mutated HEAD, workspace or policy".into());
            }
        }
        if text(&project.root,&["rev-parse","HEAD"])? != head || policy_digest(&project.root,&effective.validation,seconds)? != digest {
            return Err("base or policy changed during historical validation".into());
        }
        let evidence = serde_json::json!({"schema_version":2,"task_id":task_id,"spec_sha256":task.sha256,"validation_policy_sha256":digest,"commit_head":head,"provenance":"owner-admitted-legacy-revalidation","source_identity":source.source_identity,"source_row_digest":source.row_digest,"legacy_verified_row":row,"owner":owner,"commands":commands});
        state.connection().execute("INSERT OR IGNORE INTO historical_evidence(task_id,code_head,policy_revision,evidence) VALUES (?1,?2,?3,?4)",rusqlite::params![task_id,head,digest,evidence.to_string()]).map_err(|e|e.to_string())?;
        Ok(head)
    }.await;
    if git(
        &path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .is_ok_and(|s| s.is_empty())
    {
        if let Err(error) = git(&project.root, &["worktree", "remove", name]) {
            eprintln!("historical validation worktree retained at {name}: {error}");
        }
    } else {
        eprintln!("historical validation worktree retained at {name}; inspect manually");
    }
    result
}
