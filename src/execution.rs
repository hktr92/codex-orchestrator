//! One explicitly selected task through admission, runtime execution, and durable agent outcome.
//! Validation and Git integration intentionally belong to later host-runner work.

use crate::{
    codex::{
        ApprovalMode, CodexAdapter, RequestDecision, RuntimeEvent, RuntimePolicy, ThreadId,
        TurnStatus,
    },
    controls,
    preflight::run_preflight,
    progress::Progress,
    project::{EffectiveTask, Project, TaskSpec},
    state::{
        AttemptStatus, ExecutionRecord, ExecutionStatus, RepositoryState, RuntimeStatus,
        UsageSnapshot,
    },
    workspace::GitRepository,
};
use serde_json::Value;
use sha2::Digest;
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug)]
pub struct RunOptions {
    pub project_root: PathBuf,
    pub task_id: String,
    pub codex_executable: PathBuf,
    pub interactive: bool,
    pub model_override: Option<String>,
    pub effort_override: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentOutcome {
    CompletedUnvalidated,
    Failed(String),
    Interrupted,
    Unknown(String),
    BlockedInput,
}

#[derive(Clone, Debug)]
pub struct RunReport {
    pub task_id: String,
    pub execution_id: String,
    pub attempt_id: String,
    pub session_id: String,
    pub provider_session_id: Option<String>,
    pub provider_turn_id: Option<String>,
    pub workspace_path: PathBuf,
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

fn new_id(prefix: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{prefix}-{time}-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn read_workspace_instructions(workspace: &Path) -> Result<Vec<u8>, String> {
    let path = workspace.join("AGENTS.md");
    std::fs::read(&path).map_err(|error| format!("read workspace AGENTS.md: {error}"))
}

fn make_prompt(task: &TaskSpec, instructions: &[u8]) -> Result<String, String> {
    let instructions =
        std::str::from_utf8(instructions).map_err(|_| "AGENTS.md is not valid UTF-8")?;
    let specification =
        std::str::from_utf8(&task.bytes).map_err(|_| "task specification is not valid UTF-8")?;
    Ok(format!(
        "You are executing one explicitly selected task in this repository. Follow AGENTS.md and the selected canonical task specification. Make only the requested scoped workspace edits. Do not stage, commit, push, merge, invoke task.py, Codex, or nested coding agents. Do not claim validation or integration success.\n\n--- AGENTS.md ---\n{instructions}\n\n--- Canonical task {} ---\n{specification}",
        task.metadata.id
    ))
}

pub(crate) fn effort_supported(model: &controls::ModelInfo, effort: &str) -> bool {
    let Some(efforts) = model.supported_reasoning_efforts.as_ref() else {
        return false;
    };
    efforts.iter().any(|entry| {
        entry.as_str() == Some(effort)
            || entry.get("reasoningEffort").and_then(Value::as_str) == Some(effort)
    })
}

fn usage_snapshot(value: Option<&crate::codex::UsageBreakdown>) -> UsageSnapshot {
    let to_i64 = |number: Option<u64>| number.and_then(|number| i64::try_from(number).ok());
    value.map_or_else(UsageSnapshot::default, |value| UsageSnapshot {
        input_tokens: to_i64(value.input_tokens),
        cached_input_tokens: to_i64(value.cached_input_tokens),
        output_tokens: to_i64(value.output_tokens),
        reasoning_tokens: to_i64(value.reasoning_output_tokens),
        total_tokens: to_i64(value.total_tokens),
    })
}

pub(crate) fn safe_rate_limit_observation(value: &Value) -> Value {
    fn filter(value: &Value, depth: usize) -> Value {
        if depth > 5 {
            return Value::Null;
        }
        match value {
            Value::Object(object) => {
                let allowed = [
                    "ratelimits",
                    "limit",
                    "remaining",
                    "usedpercent",
                    "windowdurationmins",
                    "resetsat",
                    "resetat",
                    "resetafterseconds",
                    "window",
                    "name",
                    "primary",
                    "secondary",
                ];
                Value::Object(
                    object
                        .iter()
                        .filter_map(|(key, value)| {
                            let normalized = key
                                .chars()
                                .filter(|character| character.is_ascii_alphanumeric())
                                .flat_map(char::to_lowercase)
                                .collect::<String>();
                            allowed
                                .contains(&normalized.as_str())
                                .then(|| (key.clone(), filter(value, depth + 1)))
                        })
                        .collect(),
                )
            }
            Value::Array(values) => Value::Array(
                values
                    .iter()
                    .map(|value| filter(value, depth + 1))
                    .collect(),
            ),
            Value::Number(_) | Value::Bool(_) | Value::String(_) => value.clone(),
            Value::Null => Value::Null,
        }
    }
    filter(value, 0)
}

fn policy_snapshot(
    effective: &EffectiveTask,
    interactive: bool,
    validation_timeout_seconds: u64,
    policy_digest: &str,
) -> String {
    let approval = if interactive && effective.approval_mode == "on-request" {
        "on-request"
    } else {
        "never"
    };
    serde_json::json!({
        "model":effective.model,
        "effort":effective.effort,
        "sandbox":"workspace-write",
        "network_access":effective.network,
        "approval_policy":approval,
        "mode": if approval == "never" { "unattended" } else { "interactive" },
        "validation_policy_sha256":policy_digest,
        "validation_commands":effective.validation,
        "validation_timeout_seconds":validation_timeout_seconds,
    })
    .to_string()
}

/// Execute one selected task. The executable path is the narrow runtime injection point used by
/// offline fake-process tests; no other runtime is started by this lifecycle.
pub async fn run(options: RunOptions) -> Result<RunReport, String> {
    run_with_progress(options, false).await
}

/// The CLI opts into live stderr progress; library callers retain silent execution.
pub async fn run_with_progress(
    options: RunOptions,
    show_progress: bool,
) -> Result<RunReport, String> {
    scoped(options, show_progress, None).await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn scoped(
    options: RunOptions,
    show_progress: bool,
    dispatch: Option<&crate::queue::Dispatch<'_>>,
) -> Result<RunReport, String> {
    let mut progress = Progress::new(show_progress);
    progress.phase(format!("Preparing {}", options.task_id));
    let project = Project::load(&options.project_root)?;
    crate::scheduler::TaskGraph::from_tasks(&project.tasks)?;
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == options.task_id)
        .ok_or_else(|| format!("selected task {} was not found", options.task_id))?;
    let effective = project.effective(
        task,
        options.model_override.as_deref(),
        options.effort_override.as_deref(),
    )?;

    let repository = GitRepository::discover(&project.root)?;
    let _lock = if dispatch.is_none() {
        Some(RepositoryState::lock_repository(&project.root).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let evidence = crate::scheduler::EvidenceStore::open(&project.root)?;
    crate::scheduler::require_ready(&project, &task.metadata.id, &project.root, None, &evidence)?;
    let lock_state = RepositoryState::open(&project.root).map_err(|error| error.to_string())?;
    progress.phase("Resolving workspace");
    let workspace = repository.resolve_workspace(&project, task)?;
    progress.phase(format!("Workspace ready: {}", workspace.path.display()));
    let target_branch = if workspace.branch.is_empty() {
        None
    } else {
        Some(workspace.branch.as_str())
    };
    let evidence = crate::scheduler::EvidenceStore::open(&workspace.path)?;
    crate::scheduler::require_ready(
        &project,
        &task.metadata.id,
        &workspace.path,
        target_branch,
        &evidence,
    )?;
    if lock_state
        .has_unresolved_task_execution(&task.metadata.id)
        .map_err(|error| error.to_string())?
        || lock_state
            .has_unresolved_workspace_execution(&workspace.id, &workspace.path)
            .map_err(|error| error.to_string())?
    {
        return Err(
            "task or workspace has an unresolved execution; refusing an automatic replay".into(),
        );
    }
    workspace.verify_task_spec(&project, task)?;
    task.metadata.verify_oracles(&workspace.path)?;
    progress.phase("Running preflight");
    let preflight = run_preflight(
        &workspace,
        &project.root,
        &task.path,
        &task.bytes,
        &effective.preflight,
        Duration::from_secs(project.config.runtime.command_timeout_seconds),
    )
    .await;
    if !preflight.passed {
        return Err(format!(
            "preflight failed before runtime start: {:?}",
            preflight.error
        ));
    }

    progress.phase("Preflight passed; checking runtime compatibility");
    let command_timeout = project.config.runtime.command_timeout_seconds;
    let validation_policy =
        crate::validation::policy_digest(&project.root, &effective.validation, command_timeout)?;
    if crate::validation::policy_digest(&workspace.path, &effective.validation, command_timeout)?
        != validation_policy
    {
        return Err("workspace validation policy differs from project policy".into());
    }

    // Unknown versions are admitted only after the actual non-model handshake and required
    // model/list check. A selected model and requested reasoning effort must be advertised.
    let version = controls::installed_version(
        options
            .codex_executable
            .to_str()
            .ok_or("runtime executable path is not UTF-8")?,
    )
    .map_err(|error| format!("runtime compatibility check failed: {error}"))?;
    let mut probe_config = controls::default_config(&options.codex_executable, &workspace.path);
    probe_config.startup_timeout =
        Duration::from_secs(project.config.runtime.startup_timeout_seconds);
    probe_config.request_timeout =
        Duration::from_secs(project.config.runtime.request_timeout_seconds);
    probe_config.shutdown_timeout =
        Duration::from_secs(project.config.runtime.shutdown_timeout_seconds);
    let (_compatibility, capabilities) =
        controls::check_compatibility(probe_config, version.clone())
            .await
            .map_err(|error| format!("runtime compatibility check failed: {error}"))?;
    let model = capabilities
        .models
        .iter()
        .find(|model| model.id == effective.model || model.model == effective.model)
        .ok_or_else(|| format!("requested model {:?} is not available", effective.model))?;
    if !effort_supported(model, &effective.effort) {
        return Err(format!(
            "requested reasoning effort {:?} is not advertised for model {:?}",
            effective.effort, effective.model
        ));
    }
    workspace.verify_task_spec(&project, task)?;
    task.metadata.verify_oracles(&workspace.path)?;
    if crate::validation::policy_digest(&workspace.path, &effective.validation, command_timeout)?
        != validation_policy
    {
        return Err("validation policy changed before runtime start".into());
    }
    if let Some(q) = dispatch {
        q.probe(
            &capabilities,
            &effective,
            &task.sha256,
            &validation_policy,
            &version,
        )?;
    }
    progress.phase(format!(
        "Runtime compatible: {} / {}",
        effective.model, effective.effort
    ));
    if project.config.workspace.strategy == "batch-worktree" {
        progress.phase("Checking initial branch publication");
        crate::publication::publish_locked(
            &project,
            &lock_state,
            &workspace.path,
            &workspace.branch,
            &workspace.head,
        )
        .await?;
        progress.phase("Branch publication confirmed");
    }
    let instructions = read_workspace_instructions(&workspace.path)?;
    let prompt = make_prompt(task, &instructions)?;
    let interactive = options.interactive
        && effective.approval_mode == "on-request"
        && std::io::IsTerminal::is_terminal(&std::io::stdin());

    // Keep a dedicated state connection while the repository-wide guard remains held.
    let mut state = RepositoryState::open(&workspace.path).map_err(|error| error.to_string())?;
    let project_id = format!(
        "project-{:x}",
        sha2::Sha256::digest(project.root.as_os_str().as_encoded_bytes())
    );
    let workspace_id = workspace.id.clone();
    let revision_id = format!("revision-{}-{}", task.metadata.id, task.sha256);
    let execution_id = new_id("execution");
    let attempt_id = new_id("attempt");
    let session_id = new_id("session");
    let turn_record_id = new_id("provider-turn");
    let current_head = workspace.head.clone();
    let report_context = ReportContext {
        workspace: &workspace,
        task,
        effective: &effective,
        validation_timeout_seconds: command_timeout,
        validation_policy_sha256: &validation_policy,
    };
    if !state
        .record_exists("projects", &project_id)
        .map_err(|error| error.to_string())?
    {
        state
            .create_project(&project_id, project.root.to_string_lossy().as_ref())
            .map_err(|error| error.to_string())?;
    }
    if !state
        .record_exists("workspaces", &workspace_id)
        .map_err(|error| error.to_string())?
    {
        state
            .create_workspace(
                &workspace_id,
                &project_id,
                workspace.path.to_string_lossy().as_ref(),
                Some(&workspace.branch),
                Some(&workspace.base_commit),
            )
            .map_err(|error| error.to_string())?;
    }
    if !state
        .record_exists("task_revisions", &revision_id)
        .map_err(|error| error.to_string())?
    {
        state
            .create_task_revision(
                &revision_id,
                &project_id,
                &task.metadata.id,
                &task.sha256,
                &task.bytes,
                &task.sha256,
            )
            .map_err(|error| error.to_string())?;
    }
    state
        .create_execution(ExecutionRecord {
            id: &execution_id,
            workspace_id: &workspace_id,
            task_revision_id: &revision_id,
            model: &effective.model,
            effort: &effective.effort,
            policy: &policy_snapshot(&effective, interactive, command_timeout, &validation_policy),
            code_head: Some(&current_head),
        })
        .map_err(|error| error.to_string())?;
    for command in &preflight.commands {
        let detail = serde_json::json!({"argv":command.argv,"exit_code":command.status,"duration_ms":command.duration.as_millis(),"stdout":command.stdout,"stderr":command.stderr,"error":command.error,"capture":"bounded; truncation status unavailable"}).to_string();
        let _ = state.record_event(
            &execution_id,
            "preflight_command",
            if command.status == Some(0) && command.error.is_none() {
                "passed"
            } else {
                "failed"
            },
            Some(&detail),
        );
    }
    state
        .transition_execution(&execution_id, ExecutionStatus::Running)
        .map_err(|error| error.to_string())?;
    let _ = state.record_event(&execution_id, "execution", "started", None);
    state
        .create_attempt(&attempt_id, &execution_id, 1)
        .map_err(|error| error.to_string())?;
    state
        .create_runtime_session(&session_id, &execution_id, &attempt_id, "codex-app-server")
        .map_err(|error| error.to_string())?;
    state
        .create_provider_turn(&turn_record_id, &session_id, 1, None)
        .map_err(|error| error.to_string())?;

    if let Some(q) = dispatch {
        q.reserve(
            &state,
            &execution_id,
            &attempt_id,
            &effective,
            &capabilities,
        )?;
    }
    execute_attempt(
        &options,
        &project,
        &mut state,
        report_context,
        AttemptPlan {
            structured: dispatch.is_some(),
            execution_id,
            attempt_id,
            session_id,
            turn_record_id,
            prompt,
            interactive,
            resume: None,
        },
        &mut progress,
    )
    .await
}

struct AttemptPlan {
    structured: bool,
    execution_id: String,
    attempt_id: String,
    session_id: String,
    turn_record_id: String,
    prompt: String,
    interactive: bool,
    resume: Option<(String, String, String)>,
}

async fn execute_attempt(
    options: &RunOptions,
    project: &Project,
    state: &mut RepositoryState,
    report_context: ReportContext<'_>,
    plan: AttemptPlan,
    progress: &mut Progress,
) -> Result<RunReport, String> {
    let AttemptPlan {
        structured,
        execution_id,
        attempt_id,
        session_id,
        turn_record_id,
        prompt,
        interactive,
        resume,
    } = plan;
    let prompt = if structured {
        format!(
            "{prompt}\nReturn a version 1 final JSON report matching outputSchema. Use implemented only for finished work with empty remaining, incomplete with specific remaining work, or needs_input, blocked or failed. Checks are claims only."
        )
    } else {
        prompt
    };
    let workspace = report_context.workspace;
    let effective = report_context.effective;
    let provider_policy = RuntimePolicy {
        mode: if interactive {
            ApprovalMode::Interactive
        } else {
            ApprovalMode::Unattended
        },
        network_access: effective.network,
        cwd: workspace.path.clone(),
        model: effective.model.clone(),
    };
    let mut runtime_config = controls::default_config(&options.codex_executable, &workspace.path);
    runtime_config.startup_timeout =
        Duration::from_secs(project.config.runtime.startup_timeout_seconds);
    runtime_config.request_timeout =
        Duration::from_secs(project.config.runtime.request_timeout_seconds);
    runtime_config.shutdown_timeout =
        Duration::from_secs(project.config.runtime.shutdown_timeout_seconds);
    progress.phase(format!(
        "Execution {execution_id}: connecting to App Server"
    ));
    let mut adapter = match CodexAdapter::connect(runtime_config, provider_policy).await {
        Ok(adapter) => adapter,
        Err(error) => {
            state
                .transition_provider_turn(&turn_record_id, RuntimeStatus::Unknown)
                .map_err(|e| e.to_string())?;
            state
                .transition_runtime_session(&session_id, RuntimeStatus::Unknown)
                .map_err(|e| e.to_string())?;
            state
                .transition_attempt(&attempt_id, AttemptStatus::Unknown)
                .map_err(|e| e.to_string())?;
            state
                .transition_execution(&execution_id, ExecutionStatus::Unknown)
                .map_err(|e| e.to_string())?;
            return Ok(report(
                (execution_id, attempt_id, session_id),
                (None, None),
                report_context,
                AgentOutcome::Unknown(error.to_string()),
            ));
        }
    };

    let started = if let Some((id, previous_turn, previous_status)) = resume {
        progress.phase("Resuming recorded provider session");
        state
            .set_runtime_session_id(&session_id, &id)
            .map_err(|e| e.to_string())?;
        let thread = ThreadId(id);
        async {
            adapter.resume_thread(thread.clone()).await?;
            let history = adapter.read_thread(&thread).await?;
            check_terminal_history(
                &history,
                &workspace.path,
                &previous_turn,
                Some(&previous_status),
                false,
            )
            .map_err(crate::codex::AdapterError::UnknownOutcome)?;
            Ok(thread)
        }
        .await
    } else {
        progress.phase("Starting provider session");
        adapter.start_thread().await
    };
    let provider_session_id = match started {
        Ok(ThreadId(id)) => {
            state
                .set_runtime_session_id(&session_id, &id)
                .map_err(|error| error.to_string())?;
            Some(id)
        }
        Err(error) => {
            let unknown = adapter.outcome_uncertain()
                || matches!(error, crate::codex::AdapterError::UnknownOutcome(_));
            let status = if unknown {
                RuntimeStatus::Unknown
            } else {
                RuntimeStatus::Failed
            };
            let _shutdown = adapter.shutdown().await;
            state
                .transition_provider_turn(&turn_record_id, status)
                .map_err(|e| e.to_string())?;
            state
                .transition_runtime_session(&session_id, status)
                .map_err(|e| e.to_string())?;
            state
                .transition_attempt(
                    &attempt_id,
                    if unknown {
                        AttemptStatus::Unknown
                    } else {
                        AttemptStatus::Failed
                    },
                )
                .map_err(|e| e.to_string())?;
            state
                .transition_execution(
                    &execution_id,
                    if unknown {
                        ExecutionStatus::Unknown
                    } else {
                        ExecutionStatus::AgentFailed
                    },
                )
                .map_err(|e| e.to_string())?;
            return Ok(report(
                (execution_id, attempt_id, session_id),
                (None, None),
                report_context,
                if unknown {
                    AgentOutcome::Unknown(error.to_string())
                } else {
                    AgentOutcome::Failed(error.to_string())
                },
            ));
        }
    };
    progress.phase(format!(
        "Session {}: starting turn",
        provider_session_id.as_deref().unwrap_or("unknown")
    ));
    let turn_id = match adapter
        .start_turn(
            &prompt,
            Some(&effective.effort),
            structured.then(crate::outcome::schema),
        )
        .await
    {
        Ok(turn) => {
            state
                .set_provider_turn_id(&turn_record_id, &turn.0)
                .map_err(|error| error.to_string())?;
            turn
        }
        Err(error) => {
            let unknown = adapter.outcome_uncertain()
                || matches!(error, crate::codex::AdapterError::UnknownOutcome(_));
            let status = if unknown {
                RuntimeStatus::Unknown
            } else {
                RuntimeStatus::Failed
            };
            let _shutdown = adapter.shutdown().await;
            state
                .transition_provider_turn(&turn_record_id, status)
                .map_err(|e| e.to_string())?;
            state
                .transition_runtime_session(&session_id, status)
                .map_err(|e| e.to_string())?;
            state
                .transition_attempt(
                    &attempt_id,
                    if unknown {
                        AttemptStatus::Unknown
                    } else {
                        AttemptStatus::Failed
                    },
                )
                .map_err(|e| e.to_string())?;
            state
                .transition_execution(
                    &execution_id,
                    if unknown {
                        ExecutionStatus::Unknown
                    } else {
                        ExecutionStatus::AgentFailed
                    },
                )
                .map_err(|e| e.to_string())?;
            return Ok(report(
                (execution_id, attempt_id, session_id),
                (provider_session_id, None),
                report_context,
                if unknown {
                    AgentOutcome::Unknown(error.to_string())
                } else {
                    AgentOutcome::Failed(error.to_string())
                },
            ));
        }
    };

    progress.phase(format!("Turn {} running", turn_id.0));
    let mut last_usage = UsageSnapshot::default();
    let mut cumulative_usage = UsageSnapshot::default();
    let mut unresolved_critical = false;
    use crate::outcome::Report;
    let mut worker = if structured {
        Report::Missing
    } else {
        Report::Unsupported
    };
    let mut final_item = crate::outcome::FinalItem::default();
    let mut provider_terminal = None;
    let idle_timeout = Duration::from_secs(project.config.runtime.turn_idle_timeout_seconds);
    let deadline = tokio::time::Instant::now()
        + Duration::from_secs(project.config.runtime.turn_timeout_seconds);
    let interrupt_timeout = Duration::from_secs(project.config.runtime.shutdown_timeout_seconds);
    let mut ctrl_c = Box::pin(tokio::signal::ctrl_c());
    let outcome = loop {
        let next = tokio::select! {
            signal = &mut ctrl_c => {
                if signal.is_err() {
                    break AgentOutcome::Unknown("failed to observe user interruption".into());
                }
                if let Err(error) = adapter.interrupt_active().await {
                    break AgentOutcome::Unknown(format!("interrupt request failed; remote outcome unknown: {error}"));
                }
                let terminal = tokio::time::timeout(interrupt_timeout, async {
                    loop {
                        match adapter.next_event().await {
                            Ok(Some(RuntimeEvent::Completed(result))) if result.id == turn_id => return Some(result.status),
                            Ok(Some(RuntimeEvent::ServerRequest(request))) => {
                                let _ = adapter.answer_server_request(request, RequestDecision::Cancel).await;
                            }
                            Ok(Some(_)) => {},
                            Ok(None) | Err(_) => return None,
                        }
                    }
                }).await;
                provider_terminal = terminal.ok().flatten();
                break match &provider_terminal {
                    Some(TurnStatus::Interrupted) => AgentOutcome::Interrupted,
                    _ => AgentOutcome::Unknown("interrupt was requested but matching interrupted terminal evidence was not observed".into()),
                };
            }
            event = tokio::time::timeout_at(
                deadline.min(tokio::time::Instant::now() + idle_timeout),
                adapter.next_event(),
            ) => event
        };
        if let Ok(Ok(Some(event))) = &next {
            progress.event(event, provider_session_id.as_deref(), &turn_id);
        }
        match next {
            Err(_) => {
                break AgentOutcome::Unknown(
                    "task turn timed out; remote outcome unknown; do not retry automatically"
                        .into(),
                );
            }
            Ok(Err(error)) => break AgentOutcome::Unknown(error.to_string()),
            Ok(Ok(None)) => {
                break AgentOutcome::Unknown(
                    "runtime stream ended before terminal evidence".into(),
                );
            }
            Ok(Ok(Some(RuntimeEvent::Historical { .. }))) => continue,
            Ok(Ok(Some(RuntimeEvent::Usage {
                thread_id,
                turn_id: usage_turn,
                usage,
            }))) => {
                if provider_session_id.as_deref() != Some(thread_id.0.as_str())
                    || usage_turn != turn_id
                {
                    unresolved_critical = true;
                    continue;
                }
                if let Some(value) = usage.last {
                    last_usage = usage_snapshot(Some(&value));
                }
                if let Some(value) = usage.total {
                    cumulative_usage = usage_snapshot(Some(&value));
                }
                state
                    .record_turn_usage(&turn_record_id, &last_usage, &cumulative_usage)
                    .map_err(|error| error.to_string())?;
            }
            Ok(Ok(Some(RuntimeEvent::Metadata {
                method,
                thread_id,
                turn_id: item_turn,
                raw,
            }))) if structured && method == "item/completed" => {
                if thread_id.as_ref().map(|t| t.0.as_str()) != provider_session_id.as_deref()
                    || item_turn.as_ref() != Some(&turn_id)
                {
                    unresolved_critical = true;
                } else {
                    final_item.observe(&raw["item"]);
                }
            }
            Ok(Ok(Some(RuntimeEvent::Metadata { method, raw, .. })))
                if method == "account/rateLimits/updated" =>
            {
                // Rate-limit events are timestamped metadata, never token usage or spend.
                let detail = serde_json::json!({"observation":safe_rate_limit_observation(&raw)})
                    .to_string();
                let _ = state.record_event(&execution_id, "rate_limit", "updated", Some(&detail));
            }
            Ok(Ok(Some(RuntimeEvent::ServerRequest(request)))) => {
                let decision = if interactive {
                    tokio::select! {
                        signal = &mut ctrl_c => {
                            let _ = signal;
                            break AgentOutcome::Unknown("interrupted during approval; reconciling shutdown".into());
                        }
                        decision = tokio::time::timeout_at(
                            deadline, crate::interaction::interactive_decision(&request)
                        ) => decision.unwrap_or(RequestDecision::Cancel),
                    }
                } else {
                    RequestDecision::Cancel
                };
                if let Err(error) = adapter.answer_server_request(request, decision).await {
                    unresolved_critical = true;
                    eprintln!("server request safely rejected: {error}");
                }
            }
            Ok(Ok(Some(RuntimeEvent::UnknownCritical { method, .. }))) => {
                eprintln!("unsupported critical runtime event: {method}");
                unresolved_critical = true;
            }
            Ok(Ok(Some(RuntimeEvent::Completed(result)))) => {
                if result.id != turn_id {
                    unresolved_critical = true;
                    continue;
                }
                if structured {
                    worker = final_item.finish(&result.raw, &turn_id.0);
                }
                provider_terminal = Some(result.status.clone());
                break match result.status {
                    TurnStatus::Completed if adapter.input_blocked() => AgentOutcome::BlockedInput,
                    TurnStatus::Completed if unresolved_critical => AgentOutcome::Unknown(
                        "terminal event followed an unresolved critical runtime event".into(),
                    ),
                    TurnStatus::Completed => AgentOutcome::CompletedUnvalidated,
                    TurnStatus::Failed => {
                        AgentOutcome::Failed("provider reported terminal failed status".into())
                    }
                    TurnStatus::Interrupted => AgentOutcome::Interrupted,
                    other => {
                        AgentOutcome::Unknown(format!("provider terminal status was {other:?}"))
                    }
                };
            }
            Ok(Ok(Some(_))) => {}
        }
    };
    progress.phase("Closing provider connection and binding candidate");
    let shutdown = adapter.shutdown().await;
    if provider_terminal.is_none() {
        provider_terminal = shutdown.terminal_status.clone();
    }
    let outcome = if shutdown.terminal_status == Some(TurnStatus::Interrupted) {
        AgentOutcome::Interrupted
    } else if outcome == AgentOutcome::CompletedUnvalidated
        && shutdown
            .terminal_status
            .is_some_and(|status| status != TurnStatus::Completed)
    {
        AgentOutcome::Unknown("shutdown evidence conflicts with completed terminal event".into())
    } else {
        outcome
    };
    let mut candidate = None;
    let outcome = if outcome == AgentOutcome::CompletedUnvalidated {
        let snapshot = (|| {
            let repo = GitRepository::discover(&workspace.path)?;
            if repo.common_dir != workspace.common_dir {
                return Err("workspace identity changed during execution".to_owned());
            }
            crate::validation::verify_candidate_identity(
                &workspace.path,
                &workspace.branch,
                &workspace.head,
            )?;
            crate::validation::require_unstaged(&workspace.path)?;
            crate::validation::candidate_digest(&workspace.path)
        })();
        match snapshot {
            Ok(digest) => {
                candidate = Some(digest);
                outcome
            }
            Err(error) => {
                AgentOutcome::Unknown(format!("cannot bind completed candidate: {error}"))
            }
        }
    } else {
        outcome
    };
    let (fallback_status, attempt_status, execution_status) = match &outcome {
        AgentOutcome::CompletedUnvalidated => (
            RuntimeStatus::Completed,
            AttemptStatus::Succeeded,
            ExecutionStatus::AgentSucceeded,
        ),
        AgentOutcome::Failed(_) => (
            RuntimeStatus::Failed,
            AttemptStatus::Failed,
            ExecutionStatus::AgentFailed,
        ),
        AgentOutcome::Interrupted => (
            RuntimeStatus::Interrupted,
            AttemptStatus::Interrupted,
            ExecutionStatus::Interrupted,
        ),
        AgentOutcome::BlockedInput | AgentOutcome::Unknown(_) => (
            RuntimeStatus::Unknown,
            AttemptStatus::Unknown,
            ExecutionStatus::Unknown,
        ),
    };
    // The provider may have completed even when the candidate or host outcome is unsafe.
    let runtime_status = match provider_terminal {
        Some(TurnStatus::Completed) => RuntimeStatus::Completed,
        Some(TurnStatus::Failed) => RuntimeStatus::Failed,
        Some(TurnStatus::Interrupted) => RuntimeStatus::Interrupted,
        _ => fallback_status,
    };
    state
        .transition_provider_turn(&turn_record_id, runtime_status)
        .map_err(|error| error.to_string())?;
    state
        .transition_runtime_session(&session_id, runtime_status)
        .map_err(|error| error.to_string())?;
    state
        .transition_attempt(&attempt_id, attempt_status)
        .map_err(|error| error.to_string())?;
    let outcome_name = match &outcome {
        AgentOutcome::CompletedUnvalidated => "completed_unvalidated",
        AgentOutcome::Failed(_) => "failed",
        AgentOutcome::Interrupted => "interrupted",
        AgentOutcome::Unknown(_) => "unknown",
        AgentOutcome::BlockedInput => "blocked_input",
    };
    state.connection().execute("INSERT INTO host_outcomes(attempt,execution,version,disposition,report,candidate,spec,policy,initial_head,session,thread,turn) VALUES (?1,?2,1,?3,?4,?5,?6,?7,?8,?9,?10,?11)", rusqlite::params![attempt_id,execution_id,outcome_name,serde_json::to_string(&worker).map_err(|e|e.to_string())?,candidate,report_context.task.sha256,report_context.validation_policy_sha256,workspace.head,session_id,provider_session_id,turn_id.0]).map_err(|e|e.to_string())?;
    if let Some(candidate) = candidate {
        state
            .complete_candidate(&execution_id, &candidate)
            .map_err(|error| error.to_string())?;
    } else {
        state
            .transition_execution(&execution_id, execution_status)
            .map_err(|error| error.to_string())?;
    }
    let outcome_detail = match &outcome {
        AgentOutcome::Failed(message) | AgentOutcome::Unknown(message) => Some(message.as_str()),
        _ => None,
    };
    let _ = state.record_event(&execution_id, "runtime", outcome_name, outcome_detail);
    progress.phase(format!("Execution outcome: {outcome_name}"));
    Ok(report(
        (execution_id, attempt_id, session_id),
        (provider_session_id, Some(turn_id.0)),
        report_context,
        outcome,
    ))
}

pub struct ReconcileOptions {
    pub project_root: PathBuf,
    pub execution_id: String,
    pub codex_executable: PathBuf,
    pub reviewed_candidate_sha256: Option<String>,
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

/// Reconcile a recorded turn from provider history without starting a model turn.
pub async fn reconcile(options: ReconcileOptions) -> Result<String, String> {
    let root = options
        .project_root
        .canonicalize()
        .map_err(|error| format!("resolve project root: {error}"))?;
    let project = Project::load(&root)?;
    let repository = GitRepository::discover(&root)?;
    let _lock = RepositoryState::lock_repository(&root).map_err(|error| error.to_string())?;
    let mut state = RepositoryState::open(&root).map_err(|error| error.to_string())?;
    let context = state
        .recovery_context(&options.execution_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| {
            format!(
                "execution {} has no provider turn history",
                options.execution_id
            )
        })?;
    let reject = |state: &mut RepositoryState, message: String| -> Result<String, String> {
        let evidence = serde_json::json!({"result":"rejected","reason":message,"execution_id":options.execution_id});
        state
            .record_reconciliation_rejection(&options.execution_id, evidence.to_string().as_bytes())
            .map_err(|error| error.to_string())?;
        Err(message)
    };
    if context.status != "running" && context.status != "unknown" {
        return reject(
            &mut state,
            format!("execution status {} is not recoverable", context.status),
        );
    }
    if context.project_root != root.to_string_lossy() {
        return reject(
            &mut state,
            "project root differs from recorded execution".into(),
        );
    }
    let task = project
        .tasks
        .iter()
        .find(|task| task.metadata.id == context.task_id)
        .ok_or_else(|| "recorded task is not present in the current project".to_owned())?;
    if task.bytes != context.spec_bytes {
        return reject(
            &mut state,
            "task specification bytes differ from the recorded revision".into(),
        );
    }
    if context.task_revision_id != format!("revision-{}-{}", task.metadata.id, task.sha256) {
        return reject(
            &mut state,
            "task revision identity differs from exact task bytes".into(),
        );
    }
    if repository.common_dir != state.paths().common_dir {
        return reject(
            &mut state,
            "repository common directory differs from recorded state".into(),
        );
    }
    let workspace_path = PathBuf::from(&context.workspace_path)
        .canonicalize()
        .map_err(|error| format!("resolve recorded workspace: {error}"))?;
    let workspace_repo = GitRepository::discover(&workspace_path)?;
    if workspace_repo.common_dir != repository.common_dir {
        return reject(
            &mut state,
            "workspace belongs to a different Git repository".into(),
        );
    }
    let branch = git_text(&workspace_path, &["branch", "--show-current"])?;
    let head = git_text(&workspace_path, &["rev-parse", "HEAD"])?;
    if branch != context.branch || head != context.initial_head {
        return reject(
            &mut state,
            "workspace branch or initial HEAD changed; preserving candidate".into(),
        );
    }
    let spec_path = task
        .path
        .strip_prefix(&project.root)
        .map_err(|_| "task specification is outside project root".to_owned())?;
    let workspace_spec = workspace_path.join(spec_path);
    if std::fs::read(&workspace_spec)
        .map_err(|error| format!("read workspace task spec: {error}"))?
        != context.spec_bytes
    {
        return reject(
            &mut state,
            "workspace task specification differs from recorded bytes".into(),
        );
    }
    let Some(provider_session_id) = context.provider_session_id.as_deref() else {
        return reject(
            &mut state,
            "provider session id is unknown; remote reconciliation is blocked".into(),
        );
    };
    let Some(provider_turn_id) = context.provider_turn_id.as_deref() else {
        return reject(
            &mut state,
            "provider turn id is unknown; remote reconciliation is blocked".into(),
        );
    };
    let policy: Value = serde_json::from_str(&context.policy_snapshot)
        .map_err(|error| format!("invalid stored policy snapshot: {error}"))?;
    let effective = project.effective(task, None, None)?;
    let policy_digest = policy
        .get("validation_policy_sha256")
        .and_then(Value::as_str)
        .ok_or_else(|| "stored validation policy digest is missing".to_owned())?;
    let command_timeout = project.config.runtime.command_timeout_seconds;
    let project_policy =
        crate::validation::policy_digest(&project.root, &effective.validation, command_timeout)?;
    let workspace_policy =
        crate::validation::policy_digest(&workspace_path, &effective.validation, command_timeout)?;
    if policy_digest != project_policy || policy_digest != workspace_policy {
        return reject(
            &mut state,
            "validation policy revision differs from the recorded execution".into(),
        );
    }
    let model = policy
        .get("model")
        .and_then(Value::as_str)
        .ok_or_else(|| "stored model policy is missing; reconciliation is blocked".to_owned())?
        .to_owned();
    let network_access = policy
        .get("network_access")
        .and_then(Value::as_bool)
        .ok_or_else(|| "stored network policy is missing".to_owned())?;
    let mode = if policy.get("approval_policy").and_then(Value::as_str) == Some("on-request") {
        ApprovalMode::Interactive
    } else {
        ApprovalMode::Unattended
    };
    let provider_policy = RuntimePolicy {
        mode,
        network_access,
        cwd: workspace_path.clone(),
        model,
    };
    let mut runtime_config = controls::default_config(&options.codex_executable, &workspace_path);
    runtime_config.startup_timeout =
        Duration::from_secs(project.config.runtime.startup_timeout_seconds);
    runtime_config.request_timeout =
        Duration::from_secs(project.config.runtime.request_timeout_seconds);
    runtime_config.shutdown_timeout =
        Duration::from_secs(project.config.runtime.shutdown_timeout_seconds);
    let mut adapter = match CodexAdapter::connect(runtime_config, provider_policy).await {
        Ok(adapter) => adapter,
        Err(error) => {
            return reject(
                &mut state,
                format!("runtime history connection failed: {error}"),
            );
        }
    };
    let history = match confirm_idle_history(
        &mut adapter,
        &ThreadId(provider_session_id.to_owned()),
        &workspace_path,
        provider_turn_id,
        None,
    )
    .await
    {
        Ok(history) => history,
        Err(error) => {
            let _ = adapter.shutdown().await;
            return reject(
                &mut state,
                format!("provider history check failed: {error}"),
            );
        }
    };
    let _ = adapter.shutdown().await;
    if history
        .pointer("/thread/cwd")
        .and_then(Value::as_str)
        .map(Path::new)
        .and_then(|path| path.canonicalize().ok())
        .as_ref()
        != Some(&workspace_path)
    {
        return reject(
            &mut state,
            "provider thread cwd differs from recorded workspace".into(),
        );
    }
    if history
        .pointer("/thread/status/type")
        .and_then(Value::as_str)
        != Some("idle")
    {
        return reject(
            &mut state,
            "provider thread is active or its idle status is missing".into(),
        );
    }
    let Some(turns) = history.pointer("/thread/turns").and_then(Value::as_array) else {
        return reject(
            &mut state,
            "provider thread/read omitted turn history".into(),
        );
    };
    let Some(turn) = turns
        .last()
        .filter(|turn| turn.get("id").and_then(Value::as_str) == Some(provider_turn_id))
    else {
        return reject(
            &mut state,
            "recorded provider turn is absent or not latest in thread history; absence is not failure".into(),
        );
    };
    let Some(status) = turn.get("status").and_then(Value::as_str) else {
        return reject(&mut state, "recorded provider turn has no status".into());
    };
    if !matches!(status, "completed" | "failed" | "interrupted") {
        return reject(
            &mut state,
            format!("provider turn status {status:?} is not terminal"),
        );
    }
    if options.reviewed_candidate_sha256.is_some() && status != "completed" {
        return reject(
            &mut state,
            "candidate review can bind only a completed provider turn".into(),
        );
    }
    let observed_candidate = if status == "completed" {
        if let Err(error) = crate::validation::require_unstaged(&workspace_path) {
            return reject(
                &mut state,
                format!("candidate has staged changes or cannot be inspected: {error}"),
            );
        }
        match crate::validation::candidate_digest(&workspace_path) {
            Ok(digest) => Some(digest),
            Err(error) => {
                return reject(&mut state, format!("cannot fingerprint candidate: {error}"));
            }
        }
    } else {
        None
    };
    if let (Some(reviewed), Some(observed)) = (
        options.reviewed_candidate_sha256.as_deref(),
        observed_candidate.as_deref(),
    ) && reviewed != observed
    {
        return reject(
            &mut state,
            format!("reviewed candidate fingerprint mismatch: observed {observed}"),
        );
    }
    let candidate_digest = if options.reviewed_candidate_sha256.is_some() {
        observed_candidate.clone()
    } else {
        None
    };
    let provenance = serde_json::json!({
        "provider":"codex-app-server","method":"thread/read",
        "provider_session_id":provider_session_id,"provider_turn_id":provider_turn_id,
        "thread_status":"idle","turn_status":status,"workspace_id":context.workspace_id,
        "branch":branch,"initial_head":head,"task_revision_id":context.task_revision_id,
        "observed_candidate_sha256":observed_candidate,"candidate_reviewed":candidate_digest.is_some(),
        "observed_at_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
    }).to_string();
    state
        .reconcile_terminal(
            &context,
            status,
            candidate_digest.as_deref(),
            provenance.as_bytes(),
        )
        .map_err(|error| error.to_string())?;
    Ok(if status == "completed" && candidate_digest.is_none() {
        format!(
            "provider turn completed; candidate remains unknown. Review the diff, then use --review-candidate-sha256 {}",
            observed_candidate.as_deref().unwrap_or("unavailable")
        )
    } else {
        format!("reconciled provider turn as {status}")
    })
}

/// A fresh App Server may report a persisted thread as notLoaded. That is not
/// idle evidence. Verify identity, cwd and terminal history before loading it,
/// then require an actual idle read of that same thread and latest turn.
fn check_terminal_history(
    history: &Value,
    path: &Path,
    expected_turn: &str,
    expected_status: Option<&str>,
    allow_unloaded: bool,
) -> Result<(), String> {
    if history
        .pointer("/thread/cwd")
        .and_then(Value::as_str)
        .map(Path::new)
        .and_then(|path| path.canonicalize().ok())
        .as_deref()
        != Some(path)
    {
        return Err("provider thread cwd differs from recorded workspace".into());
    }
    let thread_status = history
        .pointer("/thread/status/type")
        .and_then(Value::as_str);
    let turns = history
        .pointer("/thread/turns")
        .and_then(Value::as_array)
        .ok_or("missing provider turn history")?;
    let latest = turns.last().ok_or("missing provider turn history")?;
    let latest_id = latest["id"].as_str();
    let latest_status = latest["status"].as_str();
    let terminal = |status| matches!(status, Some("completed" | "failed" | "interrupted"));
    if !(thread_status == Some("idle") || allow_unloaded && thread_status == Some("notLoaded"))
        || latest_id != Some(expected_turn)
        || expected_status.is_some_and(|status| latest_status != Some(status))
        || turns.iter().any(|turn| !terminal(turn["status"].as_str()))
    {
        return Err(format!(
            "provider history not confirmed: thread_status={thread_status:?}, latest_turn={latest_id:?}, latest_status={latest_status:?}; expected idle, turn={expected_turn:?}, terminal_status={expected_status:?}"
        ));
    }
    Ok(())
}

async fn confirm_idle_history(
    adapter: &mut CodexAdapter,
    thread: &ThreadId,
    path: &Path,
    expected_turn: &str,
    expected_status: Option<&str>,
) -> Result<Value, String> {
    let mut history = adapter
        .read_thread(thread)
        .await
        .map_err(|e| e.to_string())?;
    check_terminal_history(&history, path, expected_turn, expected_status, true)?;
    if history
        .pointer("/thread/status/type")
        .and_then(Value::as_str)
        == Some("notLoaded")
    {
        // This is a non-model thread/resume. Do not start a turn here.
        adapter
            .resume_thread(thread.clone())
            .await
            .map_err(|e| format!("cannot confirm unloaded provider thread: {e}"))?;
        history = adapter
            .read_thread(thread)
            .await
            .map_err(|e| e.to_string())?;
    }
    check_terminal_history(&history, path, expected_turn, expected_status, false)?;
    Ok(history)
}

/// Explicit, task-owned follow-up. No automatic replay after ambiguous remote outcome.
pub async fn recover_attempt(
    root: &Path,
    execution_id: &str,
    codex_executable: PathBuf,
    digest: &str,
    resume: bool,
    abandon_reason: Option<&str>,
) -> Result<Option<RunReport>, String> {
    recover_attempt_with_progress(
        root,
        execution_id,
        codex_executable,
        digest,
        resume,
        abandon_reason,
        false,
    )
    .await
}

pub async fn recover_attempt_with_progress(
    root: &Path,
    execution_id: &str,
    codex_executable: PathBuf,
    digest: &str,
    resume: bool,
    abandon_reason: Option<&str>,
    show_progress: bool,
) -> Result<Option<RunReport>, String> {
    recover_scoped(
        root,
        execution_id,
        codex_executable,
        digest,
        resume,
        abandon_reason,
        show_progress,
        None,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
pub(crate) async fn recover_scoped(
    root: &Path,
    execution_id: &str,
    codex_executable: PathBuf,
    digest: &str,
    resume: bool,
    abandon_reason: Option<&str>,
    show_progress: bool,
    dispatch: Option<&crate::queue::Dispatch<'_>>,
) -> Result<Option<RunReport>, String> {
    let mut progress = Progress::new(show_progress);
    progress.phase(format!("Checking recovery for {execution_id}"));
    let project = Project::load(root)?;
    let _lock = if dispatch.is_none() {
        Some(RepositoryState::lock_repository(&project.root).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let mut state = RepositoryState::open(&project.root).map_err(|e| e.to_string())?;
    let context = state
        .recovery_context(execution_id)
        .map_err(|e| e.to_string())?
        .ok_or("execution has no owned provider history")?;
    if !matches!(
        context.status.as_str(),
        "agent_failed" | "interrupted" | "agent_succeeded" | "validation_failed"
    ) || !matches!(
        context.turn_status.as_str(),
        "completed" | "failed" | "interrupted"
    ) {
        return Err("resolve unknown or active provider outcome first; no automatic replay".into());
    }
    if context.project_root != project.root.to_string_lossy() {
        return Err("project ownership mismatch".into());
    }
    let task = project
        .tasks
        .iter()
        .find(|t| t.metadata.id == context.task_id)
        .ok_or("task no longer present")?;
    if task.bytes != context.spec_bytes {
        return Err("task revision changed".into());
    }
    let path = PathBuf::from(&context.workspace_path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let repo = GitRepository::discover(&path)?;
    if repo.root != path || repo.common_dir != state.paths().common_dir {
        return Err("workspace ownership mismatch".into());
    }
    let mut identity = sha2::Sha256::new();
    identity.update(repo.common_dir.as_os_str().as_encoded_bytes());
    identity.update([0]);
    identity.update(path.as_os_str().as_encoded_bytes());
    identity.update([0]);
    identity.update(context.branch.as_bytes());
    if format!("ws-{:x}", identity.finalize()) != context.workspace_id {
        return Err("workspace identity changed".into());
    }
    let head = git_text(&path, &["rev-parse", "HEAD"])?;
    if git_text(&path, &["branch", "--show-current"])? != context.branch {
        return Err("branch changed".into());
    }
    // Abandonment never removes local files. A continuation must still be at the original parent.
    if abandon_reason.is_none() && head != context.initial_head {
        return Err("HEAD changed; use exact committed recovery instead".into());
    }
    let relative = task
        .path
        .strip_prefix(&project.root)
        .map_err(|e| e.to_string())?;
    if std::fs::read(path.join(relative)).map_err(|e| e.to_string())? != task.bytes {
        return Err("workspace spec changed".into());
    }
    crate::validation::require_unstaged(&path)?;
    if crate::validation::candidate_digest(&path)? != digest {
        return Err("reviewed candidate fingerprint mismatch".into());
    }
    let policy: Value =
        serde_json::from_str(&context.policy_snapshot).map_err(|e| e.to_string())?;
    let model = policy["model"].as_str().ok_or("stored model missing")?;
    let effort = policy["effort"].as_str().ok_or("stored effort missing")?;
    let effort = dispatch.and_then(|q| q.effort()).unwrap_or(effort);
    let effective = project.effective(task, Some(model), Some(effort))?;
    let seconds = project.config.runtime.command_timeout_seconds;
    task.metadata.verify_oracles(&path)?;
    let policy_hash =
        crate::validation::policy_digest(&project.root, &effective.validation, seconds)?;
    if policy["validation_policy_sha256"].as_str() != Some(policy_hash.as_str())
        || crate::validation::policy_digest(&path, &effective.validation, seconds)? != policy_hash
    {
        return Err("validation policy changed".into());
    }
    let other:bool=state.connection().query_row("SELECT EXISTS(SELECT 1 FROM executions e JOIN workspaces w ON w.id=e.workspace_id WHERE w.path=?1 AND e.id!=?2 AND e.status IN ('queued','running','unknown','interrupted','agent_succeeded','validation_failed') AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id))",rusqlite::params![context.workspace_path,execution_id],|r|r.get(0)).map_err(|e|e.to_string())?;
    if other {
        return Err("another unresolved execution owns this workspace".into());
    }
    let old_thread = context
        .provider_session_id
        .as_ref()
        .ok_or("provider session unknown")?;
    let old_turn = context
        .provider_turn_id
        .as_ref()
        .ok_or("provider turn unknown")?;
    // Non-model history check: no newer or active turn can be silently adopted.
    let mut config = controls::default_config(&codex_executable, &path);
    config.startup_timeout = Duration::from_secs(project.config.runtime.startup_timeout_seconds);
    config.request_timeout = Duration::from_secs(project.config.runtime.request_timeout_seconds);
    config.shutdown_timeout = Duration::from_secs(project.config.runtime.shutdown_timeout_seconds);
    progress.phase("Checking recorded provider history");
    let mut adapter = CodexAdapter::connect(
        config,
        RuntimePolicy {
            mode: ApprovalMode::Unattended,
            network_access: false,
            cwd: path.clone(),
            model: model.to_owned(),
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    let history = confirm_idle_history(
        &mut adapter,
        &ThreadId(old_thread.clone()),
        &path,
        old_turn,
        Some(&context.turn_status),
    )
    .await;
    adapter.shutdown().await;
    history?;
    progress.phase("Recorded terminal turn and idle thread confirmed");
    if let Some(reason) = abandon_reason {
        state.abandon(&context, reason).map_err(|e| e.to_string())?;
        return Ok(None);
    }
    if crate::validation::candidate_digest(&path)? != digest
        || git_text(&path, &["rev-parse", "HEAD"])? != context.initial_head
    {
        return Err("candidate changed during recovery checks".into());
    }
    let workspace = crate::workspace::Workspace {
        id: context.workspace_id.clone(),
        path: path.clone(),
        common_dir: repo.common_dir,
        branch: context.branch.clone(),
        base_ref: format!("refs/heads/{}", project.config.base_branch),
        base_commit: head.clone(),
        head,
        strategy: if project.config.workspace.strategy == "batch-worktree" {
            crate::workspace::WorkspaceStrategy::BatchWorktree
        } else {
            crate::workspace::WorkspaceStrategy::ExistingCheckout
        },
    };
    let options = RunOptions {
        project_root: project.root.clone(),
        task_id: task.metadata.id.clone(),
        codex_executable,
        interactive: false,
        model_override: None,
        effort_override: None,
    };
    // Keep recovery unattended; never broaden stored network/approval policy.
    if policy["network_access"].as_bool() != Some(effective.network) {
        return Err("network policy changed".into());
    }
    let version = controls::installed_version(
        options
            .codex_executable
            .to_str()
            .ok_or("non-UTF8 executable")?,
    )
    .map_err(|e| e.to_string())?;
    let mut probe = controls::default_config(&options.codex_executable, &path);
    probe.startup_timeout = Duration::from_secs(project.config.runtime.startup_timeout_seconds);
    probe.request_timeout = Duration::from_secs(project.config.runtime.request_timeout_seconds);
    probe.shutdown_timeout = Duration::from_secs(project.config.runtime.shutdown_timeout_seconds);
    let (_, capabilities) = controls::check_compatibility(probe, version.clone())
        .await
        .map_err(|e| e.to_string())?;
    if !capabilities.models.iter().any(|m| {
        (m.id == effective.model || m.model == effective.model)
            && effort_supported(m, &effective.effort)
    }) {
        return Err("stored model or effort is unavailable".into());
    }
    if let Some(q) = dispatch {
        q.probe(
            &capabilities,
            &effective,
            &task.sha256,
            &policy_hash,
            &version,
        )?;
    }
    if crate::validation::candidate_digest(&path)? != digest
        || git_text(&path, &["rev-parse", "HEAD"])? != context.initial_head
    {
        return Err("candidate changed during compatibility probe".into());
    }
    let instructions = read_workspace_instructions(&path)?;
    let prompt = format!(
        "Continue the explicitly reviewed existing candidate. Preserve its changes; address remaining task requirements.\n\n{}",
        make_prompt(task, &instructions)?
    );
    let attempt_id = new_id("attempt");
    let session_id = new_id("session");
    let turn_record_id = new_id("provider-turn");
    state
        .begin_recovery_attempt(
            &context,
            &attempt_id,
            &session_id,
            &turn_record_id,
            digest,
            if resume { "resume" } else { "continue" },
        )
        .map_err(|e| e.to_string())?;
    let report_context = ReportContext {
        workspace: &workspace,
        task,
        effective: &effective,
        validation_timeout_seconds: seconds,
        validation_policy_sha256: &policy_hash,
    };
    if let Some(q) = dispatch {
        q.reserve(&state, execution_id, &attempt_id, &effective, &capabilities)?;
    }
    execute_attempt(
        &options,
        &project,
        &mut state,
        report_context,
        AttemptPlan {
            structured: dispatch.is_some(),
            execution_id: execution_id.to_owned(),
            attempt_id,
            session_id,
            turn_record_id,
            prompt,
            interactive: false,
            resume: resume.then(|| {
                (
                    old_thread.clone(),
                    old_turn.clone(),
                    context.turn_status.clone(),
                )
            }),
        },
        &mut progress,
    )
    .await
    .map(Some)
}

#[derive(Clone, Copy)]
struct ReportContext<'a> {
    workspace: &'a crate::workspace::Workspace,
    task: &'a TaskSpec,
    effective: &'a EffectiveTask,
    validation_timeout_seconds: u64,
    validation_policy_sha256: &'a str,
}

fn report(
    ids: (String, String, String),
    provider_ids: (Option<String>, Option<String>),
    context: ReportContext<'_>,
    outcome: AgentOutcome,
) -> RunReport {
    let (execution_id, attempt_id, session_id) = ids;
    let (provider_session_id, provider_turn_id) = provider_ids;
    RunReport {
        task_id: context.task.metadata.id.clone(),
        execution_id,
        attempt_id,
        session_id,
        provider_session_id,
        provider_turn_id,
        workspace_path: context.workspace.path.clone(),
        workspace_id: context.workspace.id.clone(),
        branch: context.workspace.branch.clone(),
        initial_head: context.workspace.head.clone(),
        task_revision_id: format!(
            "revision-{}-{}",
            context.task.metadata.id, context.task.sha256
        ),
        spec_sha256: context.task.sha256.clone(),
        validation_policy_sha256: context.validation_policy_sha256.to_owned(),
        validation_commands: context.effective.validation.clone(),
        validation_timeout_seconds: context.validation_timeout_seconds,
        outcome,
    }
}

#[cfg(test)]
mod telemetry_tests {
    use super::safe_rate_limit_observation;
    use serde_json::json;

    #[test]
    fn rate_limit_allowlist_drops_account_and_auth_fields() {
        let safe = safe_rate_limit_observation(&json!({
            "rateLimits": {"primary": {"remaining": 5, "usedPercent": 25, "resetsAt": 123}},
            "accessToken": "sensitive",
            "accountId": "private"
        }));
        assert_eq!(safe["rateLimits"]["primary"]["remaining"], 5);
        assert!(safe.get("accessToken").is_none());
        assert!(safe.get("accountId").is_none());
    }
}
