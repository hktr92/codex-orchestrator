//! Sequential supervision. Only the owner policy can authorize paths or a continuation.
use crate::{
    controls::{AUDITED_CLI_VERSION, Capabilities},
    execution::{self, AgentOutcome, RunOptions},
    outcome::{Claim, Report},
    project::{EffectiveTask, Project},
    scheduler::{self, EvidenceStore},
    state::{RepositoryLock, RepositoryState},
    validation::{self, Admission, ValidationOutcome},
    workspace::git_text,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn now() -> Result<i64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(err)?
        .as_secs() as i64)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u8,
    max_tasks: u32,
    max_attempts: u32,
    duration_seconds: i64,
    max_tokens: Option<u64>,
    max_used_percent: Option<u8>,
    #[serde(deserialize_with = "crate::project::unique_map")]
    tasks: BTreeMap<String, Grant>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    spec: String,
    policy: String,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    efforts: Vec<String>,
}

fn plan(p: &Project) -> Result<scheduler::TaskPlan, String> {
    let branch = git_text(&p.root, &["branch", "--show-current"])?;
    let target = (p.config.workspace.strategy == "existing-checkout" && !branch.is_empty())
        .then_some(branch.as_str());
    scheduler::plan(p, &p.root, target, &EvidenceStore::open(&p.root)?)
}
pub fn template(root: &Path, strict: bool) -> Result<Value, String> {
    let p = Project::load(root)?;
    let mut tasks = json!({});
    let plan = plan(&p)?;
    for t in &p.tasks {
        let id = &t.metadata.id;
        let r = &plan.tasks[id];
        let e = p.effective(t, None, None)?;
        if strict
            && (t.metadata.acceptance.is_empty()
                || t.metadata
                    .acceptance
                    .iter()
                    .any(|a| a.expected_stdout.is_none() && a.oracles.is_empty()))
        {
            return Err(format!(
                "{id}: declare acceptance with expected_stdout or pinned oracles per criterion"
            ));
        }
        tasks[id] = json!({"spec":r.spec,"policy":r.policy,"paths":[],"efforts":[e.effort]});
    }
    Ok(json!({"version":1,"max_tasks":1,"max_attempts":1,"duration_seconds":1800,"tasks":tasks}))
}

impl Policy {
    fn check(&self, p: &Project) -> Result<scheduler::TaskPlan, String> {
        if self.version != 1
            || self.tasks.is_empty()
            || self.max_tasks == 0
            || self.max_attempts == 0
            || self.duration_seconds <= 0
            || self.max_tokens == Some(0)
            || matches!(self.max_used_percent, Some(0 | 101..))
        {
            return Err("invalid queue bounds".into());
        }
        let plan = plan(p)?;
        let mut protected = BTreeSet::new();
        for t in &p.tasks {
            let effective = p.effective(t, None, None)?;
            for arg in effective
                .validation
                .iter()
                .chain(&effective.preflight)
                .flatten()
            {
                let file = Path::new(arg);
                protected.insert(
                    file.strip_prefix(&p.root)
                        .or_else(|_| file.strip_prefix("."))
                        .unwrap_or(file)
                        .to_owned(),
                );
            }
        }
        for (id, g) in &self.tasks {
            let t = p
                .tasks
                .iter()
                .find(|t| t.metadata.id == *id)
                .ok_or("unknown policy task")?;
            let e = p.effective(t, None, None)?;
            let r = &plan.tasks[id];
            if r.spec != g.spec || r.policy != g.policy {
                return Err(format!("revision_changed: {id}"));
            }
            if g.efforts.first().is_some_and(|s| *s != e.effort)
                || g.efforts.len() > 7
                || g.efforts.iter().collect::<BTreeSet<_>>().len() != g.efforts.len()
                || g.efforts.iter().any(|s| !crate::project::valid_effort(s))
            {
                return Err("invalid ordered effort policy".into());
            }
            if g.paths.is_empty() {
                if g.efforts.len() > 1 {
                    return Err("adaptive continuation requires exact paths".into());
                }
                continue;
            }
            if p.config.workspace.strategy != "batch-worktree"
                || g.paths.iter().collect::<BTreeSet<_>>().len() != g.paths.len()
            {
                return Err(
                    "automatic admission requires distinct paths and batch-worktree".into(),
                );
            }
            for path in &g.paths {
                if path.split('/').any(|s| {
                    matches!(
                        s,
                        "" | "."
                            | ".."
                            | ".git"
                            | ".github"
                            | ".agents"
                            | "AGENTS.md"
                            | "orchestrator.toml"
                            | ".gitmodules"
                            | ".gitattributes"
                            | ".gitignore"
                    )
                }) || path.contains(['*', '?', '[', ']', '\\', ':'])
                    || path.chars().any(char::is_control)
                    || path.starts_with('-')
                    || Path::new(path).starts_with(&p.config.tasks_dir)
                    || p.config.commands.validation_inputs.contains(path)
                    || p.tasks.iter().any(|t| {
                        t.metadata
                            .acceptance
                            .iter()
                            .any(|c| c.oracles.contains_key(path))
                    })
                    || protected.contains(Path::new(path))
                {
                    return Err(format!("unsafe or protected path {path}"));
                }
            }
        }
        Ok(plan)
    }
}
#[derive(Debug, PartialEq)]
enum Action {
    Validate,
    Continue,
    Stop(&'static str),
}
fn decide(report: &Report, manual: bool, more: bool) -> Action {
    match report {
        Report::Structured(r) => match r.status {
            Claim::NeedsInput => Action::Stop("needs_input"),
            Claim::Failed => Action::Stop("worker_failed"),
            Claim::Blocked => Action::Stop("worker_blocked"),
            _ if manual => Action::Stop("manual_review"),
            Claim::Implemented => Action::Validate,
            Claim::Incomplete if more => Action::Continue,
            Claim::Incomplete => Action::Stop("effort_exhausted"),
        },
        Report::Missing => Action::Stop("missing_report"),
        Report::Malformed => Action::Stop("malformed_report"),
        Report::Unsupported => Action::Stop("unsupported_report"),
        Report::Oversized => Action::Stop("oversized_report"),
        Report::Contradictory => Action::Stop("contradictory_report"),
    }
}

fn quota(value: &Value, threshold: u8, time: i64) -> Result<(), String> {
    let limits = &value["rateLimits"];
    for key in ["primary", "secondary"] {
        let w = &limits[key];
        if key == "secondary" && w.is_null() {
            continue;
        }
        let used = w["usedPercent"]
            .as_u64()
            .filter(|x| *x <= 100)
            .ok_or("quota_unknown")?;
        let reset = w["resetsAt"].as_i64().ok_or("quota_unknown")?;
        let duration = w["windowDurationMins"]
            .as_i64()
            .and_then(|x| x.checked_mul(60))
            .ok_or("quota_unknown")?;
        if reset <= time || reset - time > duration {
            return Err("quota_stale".into());
        }
        if used >= threshold.into() {
            return Err(format!("quota_exhausted: {key} resets at {reset}"));
        }
    }
    Ok(())
}
fn usage(c: &Connection, id: &str) -> Result<Option<u64>, String> {
    // Each queue attempt starts a new session. Never add cumulative thread totals.
    c.query_row(
        "SELECT CASE WHEN count(*)=0 THEN 0
            WHEN count(*)=count(DISTINCT json_array(s.provider,s.provider_session_id,t.provider_turn_id))
            AND min(coalesce(
                length(s.provider_session_id)>0 AND length(t.provider_turn_id)>0
                AND t.last_total_tokens=t.last_input_tokens+t.last_output_tokens
                AND t.last_cached_input_tokens BETWEEN 0 AND t.last_input_tokens
                AND t.last_reasoning_tokens BETWEEN 0 AND t.last_output_tokens,0))
            THEN sum(t.last_total_tokens) END
         FROM queue_dispatch d
         LEFT JOIN runtime_sessions s ON s.attempt_id=d.attempt
         LEFT JOIN provider_turns t ON t.runtime_session_id=s.id
         WHERE d.run=?1", [id],|r|r.get(0)
    ).map_err(err)
}

fn gate(c: &Connection, id: &str, p: &Policy, time: i64, new_task: bool) -> Result<(), String> {
    let (last, end, tasks, attempts): (i64, i64, u32, u32) = c
        .query_row(
            "SELECT last_seen,deadline,
           (SELECT count(DISTINCT task) FROM queue_dispatch WHERE run=?1),
           (SELECT count(*) FROM queue_dispatch WHERE run=?1)
         FROM queue_runs WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(err)?;
    if time < last {
        return Err("clock_rollback".into());
    }
    if time >= end {
        return Err("deadline".into());
    }
    if let Some(max) = p.max_tokens
        && usage(c, id)?.ok_or("usage_unknown")? >= max
    {
        return Err("token_limit".into());
    }
    if attempts >= p.max_attempts {
        return Err("attempt_limit".into());
    }
    if new_task && tasks >= p.max_tasks {
        return Err("task_limit".into());
    }
    Ok(())
}

pub(crate) struct Dispatch<'a> {
    guard: &'a RepositoryLock,
    stopped: &'a std::sync::atomic::AtomicBool,
    id: &'a str,
    policy: &'a Policy,
    task: &'a str,
    step: usize,
    previous: Option<(&'a str, &'a str)>,
    source: &'a Path,
    digest: &'a str,
}
impl Dispatch<'_> {
    fn authorized(&self) -> Result<(), String> {
        if self.stopped.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("paused".into());
        }
        if format!("{:x}", Sha256::digest(fs::read(self.source).map_err(err)?)) != self.digest {
            return Err("policy_changed".into());
        }
        Ok(())
    }

    fn grant(&self) -> &Grant {
        &self.policy.tasks[self.task]
    }
    pub fn effort(&self) -> Option<&str> {
        self.grant().efforts.get(self.step).map(String::as_str)
    }
    pub fn probe(
        &self,
        c: &Capabilities,
        e: &EffectiveTask,
        spec: &str,
        policy: &str,
        version: &str,
    ) -> Result<(), String> {
        self.authorized()?;
        let g = self.grant();
        if g.spec != spec || g.policy != policy || self.effort().is_some_and(|x| x != e.effort) {
            return Err("revision_changed".into());
        }
        if version != AUDITED_CLI_VERSION {
            return Err("unsupported_output_schema".into());
        }
        if !c.models.iter().any(|m| {
            (m.id == e.model || m.model == e.model)
                && g.efforts.iter().all(|l| execution::effort_supported(m, l))
        }) {
            return Err("unsupported_effort".into());
        }
        if let Some(limit) = self.policy.max_used_percent {
            quota(
                c.rate_limits.as_ref().ok_or("quota_unknown")?,
                limit,
                now()?,
            )?
        }
        Ok(())
    }
    pub fn reserve(
        &self,
        state: &RepositoryState,
        execution: &str,
        attempt: &str,
        e: &EffectiveTask,
        cap: &Capabilities,
    ) -> Result<(), String> {
        let c = state.connection();
        let time = now()?;
        self.authorized()?;
        gate(c, self.id, self.policy, time, self.step == 0)?;
        if let Some(limit) = self.policy.max_used_percent {
            quota(
                cap.rate_limits.as_ref().ok_or("quota_unknown")?,
                limit,
                time,
            )?
        }
        let tx = c.unchecked_transaction().map_err(err)?;
        tx.execute("UPDATE executions SET effective_effort=?2,policy_snapshot=json_set(policy_snapshot,'$.effort',?2) WHERE id=?1",params![execution,e.effort]).map_err(err)?;
        let reason = if self.step == 0 {
            "initial"
        } else {
            "incomplete_new_session"
        };
        tx.execute(
"INSERT INTO queue_dispatch(attempt,run,execution,task,model,effort,previous,reason,created,policy,quota,candidate)
 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
params![attempt,self.id,execution,self.task,e.model,e.effort,self.previous.map(|x|x.0),reason,time,self.digest,cap.rate_limits.as_ref().map(|v|execution::safe_rate_limit_observation(v).to_string()),self.previous.map(|x|x.1)]).map_err(err)?;
        tx.execute(
            "UPDATE queue_runs SET last_seen=?2, reason='in_flight' WHERE id=?1",
            params![self.id, time],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }
}

pub fn status(root: &Path, id: &str) -> Result<Value, String> {
    let state = RepositoryState::open_read_only(root)
        .map_err(err)?
        .ok_or("no queue state")?;
    let c = state.connection();
    let mut data: Value = c
        .query_row(
            "SELECT json_object('id',id,'digest',digest,'started',started,'deadline',deadline,
                'last_seen',last_seen,'reason',reason,'limits',json(limits_json))
         FROM queue_runs WHERE id=?1",
            [id],
            |r| r.get::<_, String>(0),
        )
        .map_err(err)
        .and_then(|s| serde_json::from_str(&s).map_err(err))?;
    let mut stmt=c.prepare("SELECT json_object('task',d.task,'attempt',d.attempt,'execution',d.execution,
 'ordinal',a.ordinal,'previous',d.previous,'model',d.model,'effort',d.effort,
 'decision',d.reason,'created',d.created,'quota_source','account/rateLimits/read','quota',json(d.quota),
 'status',e.status,'disposition',h.disposition,'session',h.session,'worker',json(h.report),
 'candidate',h.candidate,'thread',h.thread,'turn',h.turn,'spec',h.spec,'policy',h.policy,'head',h.initial_head,
 'workspace',w.path,'branch',w.branch,'publication',p.status,'detail',p.detail,'commit',v.code_head)
 FROM queue_dispatch d JOIN attempts a ON a.id=d.attempt JOIN executions e ON e.id=d.execution
 JOIN workspaces w ON w.id=e.workspace_id LEFT JOIN host_outcomes h ON h.attempt=d.attempt
 LEFT JOIN publication p ON p.branch=w.branch LEFT JOIN validation_evidence v ON v.execution_id=e.id WHERE d.run=?1 ORDER BY d.rowid").map_err(err)?;
    let mut rows = Vec::new();
    for row in stmt
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(err)?
    {
        rows.push(serde_json::from_str::<Value>(&row.map_err(err)?).map_err(err)?)
    }
    let tokens = usage(c, id)?;
    let max = data["limits"]["max_tokens"].as_u64();
    let count = rows
        .iter()
        .map(|r| r["task"].as_str())
        .collect::<BTreeSet<_>>()
        .len();
    data["tasks_started"] = json!(count);
    data["attempts_remaining"] = json!(
        data["limits"]["max_attempts"]
            .as_u64()
            .unwrap_or_default()
            .saturating_sub(rows.len() as u64)
    );
    data["tasks_remaining"] = json!(
        data["limits"]["max_tasks"]
            .as_u64()
            .unwrap_or_default()
            .saturating_sub(count as u64)
    );
    data["tokens"] = json!({"observed":tokens,"remaining":max.zip(tokens).map(|(m,t)|m.saturating_sub(t)),"overrun":max.zip(tokens).map(|(m,t)|t>m)});
    data["tasks_validated"] = json!(
        rows.iter()
            .filter(|r| r["status"] == "validated")
            .map(|r| r["task"].as_str())
            .collect::<BTreeSet<_>>()
            .len()
    );
    if let Some(last) = rows.last() {
        data["next_action"] = match last["status"].as_str() {
            Some("validated") if last["publication"] == "pending" => {
                json!(["publish-only", "--task", last["task"]])
            }
            Some("validated") => json!(["tasks", "plan"]),
            _ => json!(["candidate", "--execution", last["execution"]]),
        };
    }
    data["attempts"] = json!(rows);
    Ok(data)
}

fn pending(c: &Connection, id: &str, batch: bool) -> Result<(), String> {
    let row = c
        .query_row(
            "SELECT e.id,e.status,d.task,p.status,p.head,v.code_head,
          (SELECT count(*) FROM attempts WHERE execution_id=e.id),
          (SELECT count(*) FROM queue_dispatch WHERE execution=e.id AND run=?1)
         FROM queue_dispatch d
         JOIN executions e ON e.id=d.execution
         JOIN workspaces w ON w.id=e.workspace_id
         LEFT JOIN publication p ON p.branch=w.branch
         LEFT JOIN validation_evidence v ON v.execution_id=e.id
         WHERE d.run=?1 ORDER BY d.rowid DESC LIMIT 1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, u32>(6)?,
                    r.get::<_, u32>(7)?,
                ))
            },
        )
        .optional()
        .map_err(err)?;
    if let Some((execution, status, task, published, remote, head, total, owned)) = row {
        if total != owned {
            return Err("attempt_lineage_changed".into());
        }
        if status != "validated" || head.is_none() {
            return Err(format!(
                "unresolved_{status}: inspect candidate --execution {execution} and reconcile or validate before resuming"
            ));
        }
        if batch && (published.as_deref() != Some("published") || remote != head) {
            return Err(format!("publication_pending: publish-only --task {task}"));
        }
    }
    Ok(())
}

pub async fn run(
    root: &Path,
    id: &str,
    source: &Path,
    codex: PathBuf,
    dry: bool,
) -> Result<Value, String> {
    if id.is_empty()
        || id.len() > 100
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("invalid queue id".into());
    }
    let root = root.canonicalize().map_err(err)?;
    let source = source.canonicalize().map_err(err)?;
    let worktrees = root.with_file_name(format!(
        "{}-worktrees",
        root.file_name().unwrap_or_default().to_string_lossy()
    ));
    if source.starts_with(&root) || source.starts_with(worktrees) {
        return Err("keep owner policy outside the repository".into());
    }
    let raw = fs::read_to_string(&source).map_err(err)?;
    let digest = format!("{:x}", Sha256::digest(&raw));
    let policy: Policy = serde_json::from_str(&raw).map_err(err)?;
    let lock = if dry {
        None
    } else {
        Some(RepositoryState::lock_repository(&root).map_err(err)?)
    };
    let p = Project::load(&root)?;
    let initial = policy.check(&p)?;
    let time = now()?;
    let deadline = time
        .checked_add(policy.duration_seconds)
        .ok_or("invalid deadline")?;
    let batch = p.config.workspace.strategy == "batch-worktree";
    let Some(guard) = lock else {
        let plan = initial;
        let mut result = json!({"next":plan.next,"all_done":plan.all_done,"authorized":plan.next.as_ref().is_some_and(|t|policy.tasks.contains_key(t)),"policy":digest,"limits":serde_json::from_str::<Value>(&raw).map_err(err)?,"provider_probe":"deferred"});
        if let Some(s) = RepositoryState::open_read_only(&root).map_err(err)? {
            let c = s.connection();
            if c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .map_err(err)?
                >= 9
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_runs WHERE id=?1)",
                    [id],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(err)?
            {
                let st = status(&root, id)?;
                if st["digest"] != digest {
                    return Err("policy_changed".into());
                }
                result["blocker"] = json!(
                    pending(c, id, batch)
                        .and_then(|_| gate(c, id, &policy, time, true))
                        .err()
                );
                result["run"] = st;
            }
        }
        return Ok(result);
    };
    let state = RepositoryState::open(&root).map_err(err)?;
    let c = state.connection();
    c.execute(
        "INSERT OR IGNORE INTO queue_runs VALUES(?1,?2,?3,?4,?5,?4,'starting',?6)",
        params![id, digest, root.to_str(), time, deadline, raw],
    )
    .map_err(err)?;
    if !c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM queue_runs WHERE id=?1 AND digest=?2 AND project=?3)",
            params![id, digest, root.to_str()],
            |r| r.get::<_, bool>(0),
        )
        .map_err(err)?
    {
        return Err("policy_changed or wrong project".into());
    }
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = stopped.clone();
    let listener = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.store(true, std::sync::atomic::Ordering::SeqCst)
        }
    });
    let result = supervise(
        &state, &guard, &root, id, &source, &digest, &policy, &codex, &stopped,
    )
    .await;

    listener.abort();
    let reason = match &result {
        Ok(s) => *s,
        Err(e) => e.as_str(),
    };
    c.execute(
        "UPDATE queue_runs SET reason=?2,last_seen=max(last_seen,?3) WHERE id=?1",
        params![id, reason, now()?],
    )
    .map_err(err)?;
    result?;
    status(&root, id)
}

#[allow(clippy::too_many_arguments)]
async fn supervise(
    state: &RepositoryState,
    guard: &RepositoryLock,
    root: &Path,
    id: &str,
    source: &Path,
    digest: &str,
    policy: &Policy,
    codex: &Path,
    stopped: &std::sync::atomic::AtomicBool,
) -> Result<&'static str, String> {
    let c = state.connection();
    loop {
        let project = Project::load(root)?;
        pending(c, id, project.config.workspace.strategy == "batch-worktree")?;
        let plan = policy.check(&project)?;
        let Some(task) = plan.next else {
            return Ok(if plan.all_done {
                "all_done"
            } else {
                "no_ready"
            });
        };
        let g = policy
            .tasks
            .get(&task)
            .ok_or_else(|| format!("task_not_authorized: {task}"))?;
        let mut prior: Option<(String, String, String)> = None;
        for step in 0..g.efforts.len().max(1) {
            if stopped.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok("paused");
            }
            gate(c, id, policy, now()?, step == 0)?;
            let q = Dispatch {
                guard,
                id,
                policy,
                task: &task,
                step,
                previous: prior.as_ref().map(|(_, a, d)| (a.as_str(), d.as_str())),
                source,
                digest,
                stopped,
            };
            let r = if let Some((execution, _, candidate)) = &prior {
                execution::recover_scoped(
                    root,
                    execution,
                    codex.to_owned(),
                    candidate,
                    false,
                    None,
                    true,
                    Some(&q),
                )
                .await?
                .ok_or("missing continuation")?
            } else {
                execution::scoped(
                    RunOptions {
                        project_root: root.to_owned(),
                        task_id: task.clone(),
                        codex_executable: codex.to_owned(),
                        interactive: false,
                        model_override: None,
                        effort_override: None,
                    },
                    true,
                    Some(&q),
                )
                .await?
            };
            match r.outcome {
                AgentOutcome::CompletedUnvalidated => (),
                AgentOutcome::Failed(_) => return Ok("provider_failed"),
                AgentOutcome::Unknown(_) => return Ok("unknown"),
                AgentOutcome::Interrupted => return Ok("interrupted"),
                AgentOutcome::BlockedInput => return Ok("blocked_input"),
            }
            let (worker,candidate):(String,String)=c.query_row("SELECT report,candidate FROM host_outcomes WHERE attempt=?1 AND execution=?2 AND disposition='completed_unvalidated'",params![r.attempt_id,r.execution_id],|row|Ok((row.get(0)?,row.get(1)?))).map_err(err)?;
            let action = decide(
                &serde_json::from_str(&worker).map_err(err)?,
                g.paths.is_empty(),
                step + 1 < g.efforts.len(),
            );
            if let Action::Stop(reason) = action {
                return Ok(reason);
            }
            if stopped.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok("paused");
            }
            q.authorized()?;
            let request = validation::request_from_locked_state(root, &r.execution_id, state)?;
            let paths = validation::changed_paths(&r.workspace_path)?;
            if paths.is_empty() {
                return Ok("no_change");
            }
            if request.candidate_sha256 != candidate
                || validation::candidate_digest(&r.workspace_path)? != candidate
                || request.spec_sha256 != g.spec
                || request.validation_policy_sha256 != g.policy
                || request.initial_head != r.initial_head
            {
                return Ok("candidate_changed");
            }
            if paths.iter().any(|s| {
                let file = r.workspace_path.join(s);
                !g.paths.contains(s)
                    || !file.is_file()
                    || file.canonicalize().ok().as_ref() != Some(&file)
            }) {
                return Ok("scope_mismatch");
            }
            if action == Action::Continue {
                prior = Some((r.execution_id, r.attempt_id, candidate));
                continue;
            }
            if paths.len() != g.paths.len() {
                return Ok("scope_mismatch");
            }
            let ValidationOutcome::Validated { commit_head, .. } = validation::validate_locked(
                root.to_owned(),
                &request,
                Admission {
                    admitted: true,
                    reviewed_paths: g.paths.clone(),
                },
                q.guard,
            )
            .await
            .map_err(|e| format!("validation_failed: {e}"))?;
            crate::publication::publish_locked(
                &project,
                state,
                &r.workspace_path,
                &r.branch,
                &commit_head,
            )
            .await?;
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_requires_fresh_complete_windows() {
        let sample = |used: i64, reset: i64| json!({"rateLimits":{"primary":{"usedPercent":used,"resetsAt":reset,"windowDurationMins":5}}});
        assert!(quota(&sample(79, 400), 80, 100).is_ok());
        for v in [
            Value::Null,
            sample(-1, 200),
            sample(0, 100),
            sample(0, 401),
            sample(80, 400),
            sample(101, 200),
        ] {
            assert!(quota(&v, 80, 100).is_err())
        }
        let mut v = sample(1, 200);
        v["rateLimits"]["secondary"] = json!({});
        assert!(quota(&v, 80, 100).is_err());
    }
    #[test]
    fn budgets_use_persisted_clock_and_finite_deadline() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("../migrations/009_supervision.sql"))
            .unwrap();
        c.execute(
            "INSERT INTO queue_runs VALUES('id','digest','root',10,20,12,'paused','{}')",
            [],
        )
        .unwrap();
        let p = Policy {
            version: 1,
            max_tasks: 1,
            max_attempts: 1,
            duration_seconds: 10,
            max_tokens: None,
            max_used_percent: None,
            tasks: BTreeMap::new(),
        };
        assert!(gate(&c, "id", &p, 12, true).is_ok());
        assert_eq!(gate(&c, "id", &p, 11, true).unwrap_err(), "clock_rollback");
        assert_eq!(gate(&c, "id", &p, 20, true).unwrap_err(), "deadline");
    }
    #[test]
    fn only_incomplete_claim_allows_authorized_continuation() {
        for claim in [
            Claim::Incomplete,
            Claim::Implemented,
            Claim::Failed,
            Claim::Blocked,
            Claim::NeedsInput,
        ] {
            let r = Report::Structured(crate::outcome::WorkerReport {
                version: 1,
                status: claim,
                summary: "test".into(),
                remaining: vec![],
                checks: vec![],
            });
            assert_eq!(
                decide(&r, false, true) == Action::Continue,
                claim == Claim::Incomplete
            );
            assert_ne!(decide(&r, false, false), Action::Continue);
            assert!(matches!(decide(&r, true, true), Action::Stop(_)));
        }
        for r in [
            Report::Missing,
            Report::Malformed,
            Report::Oversized,
            Report::Unsupported,
            Report::Contradictory,
        ] {
            assert!(matches!(decide(&r, false, true), Action::Stop(_)))
        }
    }
}
