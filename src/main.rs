mod cli;
use clap::{CommandFactory, Parser};
use cli::{AgentAction, Cli, Command, ProjectAction, Recovery, RunArgs, TaskAction};
use codex_orchestrator::{
    codex::{ApprovalMode, CodexAdapter, RequestDecision, RuntimeEvent, RuntimePolicy, ThreadId},
    controls,
    interaction::interactive_decision,
};
use std::{path::PathBuf, time::Duration};

type Outcome = Result<(), Box<dyn std::error::Error>>;

#[derive(Debug)]
struct ExitSignal(i32, String);
impl std::fmt::Display for ExitSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for ExitSignal {}

#[tokio::main]
async fn main() {
    if let Err(error) = run(Cli::parse()).await {
        eprintln!("agent: {error}");
        let code = error
            .downcast_ref::<ExitSignal>()
            .map_or(2, |signal| signal.0);
        std::process::exit(code);
    }
}

fn help(name: Option<&str>) -> Outcome {
    let mut cli = Cli::command();
    cli.build();
    match name {
        Some(sub) => cli
            .find_subcommand_mut(sub)
            .expect("known subcommand")
            .print_help()?,
        None => cli.print_help()?,
    }
    Ok(())
}
async fn run(cli: Cli) -> Outcome {
    use Command::*;
    let Some(command) = cli.command else {
        return help(None);
    };
    let root = cli
        .root
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    match command {
        RunQueue {
            id,
            policy,
            codex,
            dry_run,
        } => println!(
            "{}",
            codex_orchestrator::queue::run(&root, &id, &policy, codex, dry_run).await?
        ),
        QueueStatus { id } => println!("{}", codex_orchestrator::queue::status(&root, &id)?),
        AdmitRevision {
            task,
            spec,
            policy,
            head,
        } => codex_orchestrator::scheduler::admit_revision(&root, &task, &spec, &policy, &head)?,
        Tasks {
            action: Some(TaskAction::Check { strict }),
        } => println!("{}", codex_orchestrator::queue::template(&root, strict)?),

        Candidate { execution } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&codex_orchestrator::validation::inspect_candidate(
                    &root, &execution
                )?)?
            );
        }
        Resume(opts) => return recover(root, opts, true, None).await,
        Continue(opts) => return recover(root, opts, false, None).await,
        Abandon { recovery, reason } => return recover(root, recovery, false, Some(reason)).await,
        ValidateCommit {
            execution: id,
            head,
            admit,
        } => {
            if !admit {
                return Err("explicit --admit required".into());
            }
            let result = codex_orchestrator::validation::retry_committed(&root, &id, &head).await?;
            println!("{result:?}");
            let project = codex_orchestrator::project::Project::load(&root)?;
            if project.config.workspace.strategy == "batch-worktree" {
                let state = codex_orchestrator::state::RepositoryState::open_read_only(&root)?
                    .ok_or("missing state")?;
                let task = state
                    .validation_context(&id)?
                    .ok_or("missing execution")?
                    .task_id;
                if let Err(error) =
                    codex_orchestrator::publication::publish_task(&root, &task).await
                {
                    return Err(Box::new(ExitSignal(
                        6,
                        format!("local validation preserved: {error}"),
                    )));
                }
            }
        }
        PublishOnly { task } => {
            codex_orchestrator::publication::publish_task(&root, &task).await?;
            println!("publication confirmed");
        }
        RevalidateLegacy {
            task,
            legacy_head,
            owner,
            admit,
        } => {
            if !admit {
                return Err("explicit --admit required".into());
            }
            let head =
                codex_orchestrator::historical::revalidate(&root, &task, &legacy_head, &owner)
                    .await?;
            println!("historical revalidation passed: {head}");
        }
        ImportLegacy { source } => return run_legacy_import(root, source.into()),
        Run { task, options } => return run_task(root, task, options).await,
        Next { dry_run, options } => return run_next(root, dry_run, options).await,
        Validate {
            execution,
            scope,
            admit,
        } => return run_validation(root, execution, scope, admit).await,
        Reconcile {
            execution,
            codex,
            review_candidate_sha256,
        } => return run_reconcile(root, execution, codex.into(), review_candidate_sha256).await,
        Report { task, format } => return run_report(root, task, format),
        Logs {
            execution,
            task,
            limit,
        } => return run_logs(root, execution, task, limit),
        Sessions { task } => return run_sessions_inspection(root, task),
        Project {
            action:
                Some(ProjectAction::Prepare {
                    task,
                    destination,
                    independent_clones,
                }),
        } => {
            use codex_orchestrator::preparation::{PreparedWorkspace, TargetMode};
            let mode = if independent_clones {
                TargetMode::IndependentClone
            } else {
                TargetMode::Worktree
            };
            let workspace = PreparedWorkspace::prepare(&root, &task, &destination, mode)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                  "workspace":workspace,"cwd":workspace.cwd(),"agent_started":false
                }))?
            );
        }
        Project {
            action: Some(ProjectAction::Show),
        } => return run_inspection(root, None),
        Tasks {
            action: Some(action),
        } => return run_inspection(root, Some(action)),
        Agent {
            action: Some(action),
            codex,
        } => return run_agent(action, codex).await,
        Project { action: None } => return help(Some("project")),
        Tasks { action: None } => return help(Some("tasks")),
        Agent { action: None, .. } => return help(Some("agent")),
    }
    Ok(())
}
async fn recover(root: PathBuf, opts: Recovery, resume: bool, reason: Option<String>) -> Outcome {
    let Recovery {
        execution,
        runtime,
        review_candidate_sha256,
    } = opts;
    let result = codex_orchestrator::execution::recover_attempt_with_progress(
        &root,
        &execution,
        runtime.codex.into(),
        &review_candidate_sha256,
        resume,
        reason.as_deref(),
        !runtime.quiet,
    )
    .await?;
    if let Some(report) = result {
        return print_run_report(report);
    }
    println!("execution abandoned; local changes retained");
    Ok(())
}
async fn run_agent(command: AgentAction, executable: String) -> Outcome {
    let cwd = std::env::current_dir()?;
    let config = controls::default_config(&executable, &cwd);
    match command {
        AgentAction::Doctor | AgentAction::Models => {
            let version = controls::installed_version(&executable)?;
            let (compatibility, capabilities) =
                controls::check_compatibility(config, version).await?;
            if matches!(command, AgentAction::Doctor) {
                println!("compatibility: {}", serde_json::to_string(&compatibility)?);
                println!(
                    "requested interactive defaults: sandbox=workspace-write approvals=on-request network=off (not observed by doctor)"
                );
                println!(
                    "requested unattended defaults: sandbox=workspace-write approvals=never network=off (not observed by doctor)"
                );
                println!("experimental API: disabled");
                println!(
                    "rate limits: {}",
                    if capabilities.rate_limits.is_some() {
                        "available (payload suppressed)"
                    } else {
                        "unavailable"
                    }
                );
                println!(
                    "account: {}",
                    if capabilities.account.is_some() {
                        "available (payload suppressed)"
                    } else {
                        "unavailable"
                    }
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&capabilities.models)?);
            }
        }

        AgentAction::Probe {
            live_turn,
            workspace,
            model,
            resume_thread,
            network,
            interactive,
        } => {
            if !live_turn {
                let version = controls::installed_version(&executable)?;
                let (compatibility, capabilities) =
                    controls::check_compatibility(config, version).await?;
                println!(
                    "non-model compatibility probe: {}",
                    serde_json::to_string(&compatibility)?
                );
                println!(
                    "required model/list: available ({} models)",
                    capabilities.models.len()
                );
                println!(
                    "rate limits: {}",
                    if capabilities.rate_limits.is_some() {
                        "available"
                    } else {
                        "unavailable"
                    }
                );
                return Ok(());
            }
            let workspace = PathBuf::from(workspace.ok_or(
                "--live-turn requires --workspace pointing to an isolated disposable directory",
            )?);
            let model = model.ok_or("--live-turn requires --model from agent models")?;
            if !workspace.is_dir() {
                return Err("workspace must exist and be a directory".into());
            }
            let canonical_workspace = workspace.canonicalize()?;
            let canonical_cwd = cwd.canonicalize()?;
            if canonical_workspace == canonical_cwd
                || canonical_workspace.starts_with(&canonical_cwd)
                || canonical_cwd.starts_with(&canonical_workspace)
            {
                return Err(
                    "live smoke workspace must be isolated outside the current repository".into(),
                );
            }
            if resume_thread.is_none() && std::fs::read_dir(&canonical_workspace)?.next().is_some()
            {
                return Err("new live probe requires an empty disposable workspace".into());
            }
            let version = controls::installed_version(&executable)?;
            let (compatibility, capabilities) =
                controls::check_compatibility(config.clone(), version).await?;
            if !capabilities
                .models
                .iter()
                .any(|entry| entry.id == model || entry.model == model)
            {
                return Err(
                    format!("selected model {model:?} was not returned by model/list").into(),
                );
            }
            println!(
                "pre-turn compatibility probe: {}",
                serde_json::to_string(&compatibility)?
            );
            let policy = RuntimePolicy {
                mode: if interactive {
                    ApprovalMode::Interactive
                } else {
                    ApprovalMode::Unattended
                },
                network_access: network,
                cwd: workspace.clone(),
                model,
            };
            let mut config = controls::default_config(&executable, workspace);
            config.request_timeout = Duration::from_secs(60);
            let mut adapter = CodexAdapter::connect(config, policy.clone()).await?;
            let session = if let Some(thread) = resume_thread {
                adapter.resume_thread(ThreadId(thread)).await.map(|_| ())
            } else {
                adapter.start_thread().await.map(|_| ())
            };
            if let Err(error) = session {
                let code = if matches!(
                    &error,
                    codex_orchestrator::codex::AdapterError::UnknownOutcome(_)
                ) {
                    4
                } else {
                    2
                };
                let shutdown = adapter.shutdown().await;
                return Err(Box::new(ExitSignal(
                    code,
                    format!("session start failed: {error}; shutdown evidence: {shutdown:?}"),
                )));
            }
            let thread = adapter
                .thread_id()
                .cloned()
                .ok_or("thread identity unavailable")?;
            let turn = match adapter
                .start_turn("Please respond with the single word: ready", None, None)
                .await
            {
                Ok(turn) => turn,
                Err(error) => {
                    let code = if matches!(
                        &error,
                        codex_orchestrator::codex::AdapterError::UnknownOutcome(_)
                    ) {
                        4
                    } else {
                        2
                    };
                    let shutdown = adapter.shutdown().await;
                    return Err(Box::new(ExitSignal(
                        code,
                        format!("turn start failed: {error}; shutdown evidence: {shutdown:?}"),
                    )));
                }
            };
            println!("thread_id: {}\nturn_id: {}", thread.0, turn.0);
            println!(
                "effective policy returned by server: {}",
                serde_json::to_string(
                    adapter
                        .effective_policy()
                        .ok_or("effective policy unavailable")?
                )?
            );
            let mut unresolved_critical = false;
            let terminal = loop {
                tokio::select! {
                    signal = tokio::signal::ctrl_c() => {
                        signal?;
                        let outcome = adapter.shutdown().await;
                        eprintln!("shutdown: interrupt_request_accepted={} terminal_status={:?}", outcome.interrupt_request_accepted, outcome.terminal_status);
                        if outcome.terminal_status == Some(codex_orchestrator::codex::TurnStatus::Interrupted) {
                            return Err(Box::new(ExitSignal(3, "turn interrupted; matching terminal event confirmed".into())));
                        }
                        return Err(Box::new(ExitSignal(4, "interrupt requested but terminal outcome is unknown".into())));
                    }
                    event = tokio::time::timeout(Duration::from_secs(180), adapter.next_event()) => {
                        match event {
                            Ok(Ok(Some(RuntimeEvent::Completed(result)))) => break result,
                            Ok(Ok(Some(RuntimeEvent::Historical { method, thread_id, turn_id }))) => {
                                println!("historical event ignored for active turn: method={method} thread={} turn={}", thread_id.0, turn_id.0);
                            }
                            Ok(Ok(Some(RuntimeEvent::Usage { thread_id, turn_id, usage }))) => {
                                println!("usage: thread={} turn={} {}", thread_id.0, turn_id.0, serde_json::to_string(&usage)?);
                            }
                            Ok(Ok(Some(RuntimeEvent::ServerRequest(request)))) => {
                                let decision = if interactive { interactive_decision(&request).await } else {
                                    eprintln!("unattended request denied: method={} item_id={}", request.method, request.params.get("itemId").and_then(serde_json::Value::as_str).unwrap_or("unknown"));
                                    match request.method.as_str() {
                                        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => RequestDecision::Decline,
                                        _ => RequestDecision::Cancel,
                                    }
                                };
                                adapter.answer_server_request(request, decision).await?;
                            }
                            Ok(Ok(Some(RuntimeEvent::UnknownAdditive { method, raw })))
                                if method == "account/rateLimits/updated" =>
                            {
                                let _ = raw;
                                println!("rate-limit update observed (payload suppressed)");
                            }
                            Ok(Ok(Some(RuntimeEvent::UnknownCritical { method, .. }))) => {
                                eprintln!("unsupported critical event: {method}");
                                unresolved_critical = true;
                            }
                            Ok(Ok(Some(_))) => {}
                            Ok(Ok(None)) => {
                                let outcome = adapter.shutdown().await;
                                return Err(format!("connection ended before authoritative terminal result; shutdown evidence: {outcome:?}").into());
                            }
                            Ok(Err(error)) => {
                                let outcome = adapter.shutdown().await;
                                return Err(Box::new(ExitSignal(4, format!("runtime event could not establish a safe terminal outcome: {error}; shutdown evidence: {outcome:?}"))));
                            }
                            Err(_) => {
                                let outcome = adapter.shutdown().await;
                                return Err(Box::new(ExitSignal(4, format!("live turn timed out; remote status unknown; shutdown evidence: {outcome:?}"))));
                            }
                        }
                    }
                }
            };
            println!("terminal status: {:?}", terminal.status);
            let input_blocked = adapter.input_blocked();
            adapter.shutdown().await;
            if unresolved_critical {
                return Err(Box::new(ExitSignal(
                    4,
                    "turn ended with unresolved critical protocol events".into(),
                )));
            }
            match terminal.status {
                codex_orchestrator::codex::TurnStatus::Completed if input_blocked => {
                    return Err(Box::new(ExitSignal(
                        5,
                        "turn completed but required user input was cancelled".into(),
                    )));
                }
                codex_orchestrator::codex::TurnStatus::Completed => {}
                codex_orchestrator::codex::TurnStatus::Interrupted => {
                    return Err(Box::new(ExitSignal(3, "turn was interrupted".into())));
                }
                codex_orchestrator::codex::TurnStatus::Failed => {
                    return Err(Box::new(ExitSignal(2, "turn failed".into())));
                }
                other => {
                    return Err(Box::new(ExitSignal(
                        4,
                        format!("turn outcome is not successful: {other:?}"),
                    )));
                }
            }
        }
    }
    Ok(())
}

async fn run_task(project_root: PathBuf, task_id: String, options: RunArgs) -> Outcome {
    let RunArgs {
        runtime,
        interactive,
        model,
        effort,
    } = options;
    let codex_executable = runtime.codex.into();
    let report = codex_orchestrator::execution::run_with_progress(
        codex_orchestrator::execution::RunOptions {
            project_root,
            task_id,
            codex_executable,
            interactive,
            model_override: model,
            effort_override: effort,
        },
        !runtime.quiet,
    )
    .await?;
    print_run_report(report)
}

fn print_run_report(
    report: codex_orchestrator::execution::RunReport,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("task_id: {}", report.task_id);
    println!("execution_id: {}", report.execution_id);
    println!("workspace_id: {}", report.workspace_id);
    println!("workspace_path: {}", report.workspace_path.display());
    println!("branch: {}", report.branch);
    println!("initial_head: {}", report.initial_head);
    println!("spec_sha256: {}", report.spec_sha256);
    println!(
        "validation_policy_sha256: {}",
        report.validation_policy_sha256
    );
    println!("attempt_id: {}", report.attempt_id);
    println!("session_id: {}", report.session_id);
    println!(
        "provider_session_id: {}",
        report.provider_session_id.as_deref().unwrap_or("unknown")
    );
    println!(
        "provider_turn_id: {}",
        report.provider_turn_id.as_deref().unwrap_or("unknown")
    );
    match report.outcome {
        codex_orchestrator::execution::AgentOutcome::CompletedUnvalidated => {
            println!("outcome: agent-completed/unvalidated");
            println!("Inspect: candidate --execution {}", report.execution_id);
            println!(
                "Review git diff and untracked files; then validate --execution {} --admit --scope PATH (repeat --scope for each reviewed path)",
                report.execution_id
            );
        }
        codex_orchestrator::execution::AgentOutcome::Failed(message) => {
            return Err(Box::new(ExitSignal(2, format!("agent failed: {message}"))));
        }
        codex_orchestrator::execution::AgentOutcome::Interrupted => {
            return Err(Box::new(ExitSignal(3, "agent turn interrupted".into())));
        }
        codex_orchestrator::execution::AgentOutcome::Unknown(message) => {
            return Err(Box::new(ExitSignal(
                4,
                format!("agent outcome unknown: {message}"),
            )));
        }
        codex_orchestrator::execution::AgentOutcome::BlockedInput => {
            return Err(Box::new(ExitSignal(
                5,
                "agent blocked on required input".into(),
            )));
        }
    }
    Ok(())
}

async fn run_next(root: PathBuf, dry_run: bool, options: RunArgs) -> Outcome {
    let project = codex_orchestrator::project::Project::load(&root)?;
    let repository = codex_orchestrator::workspace::GitRepository::discover(&project.root)?;
    let branch_output = std::process::Command::new("git")
        .arg("-C")
        .arg(&repository.root)
        .args(["branch", "--show-current"])
        .output()?;
    if !branch_output.status.success() {
        return Err("git branch --show-current failed while planning".into());
    }
    let branch = String::from_utf8(branch_output.stdout)?.trim().to_owned();
    let store = codex_orchestrator::scheduler::EvidenceStore::open(&repository.root)?;
    let planning_branch = (project.config.workspace.strategy == "existing-checkout"
        && !branch.is_empty())
    .then_some(branch.as_str());
    let plan =
        codex_orchestrator::scheduler::plan(&project, &repository.root, planning_branch, &store)?;
    if dry_run {
        print_plan(&plan);
        return Ok(());
    }
    let Some(task_id) = plan.next else {
        return Err(if plan.all_done {
            "all tasks are already validated".into()
        } else {
            "no-ready task; inspect tasks plan output for dependency and execution blockers".into()
        });
    };
    println!("selected task: {task_id}");
    run_task(project.root, task_id, options).await
}
fn print_plan(plan: &codex_orchestrator::scheduler::TaskPlan) {
    for (id, status) in &plan.tasks {
        println!(
            "  {id} target={} head={} spec={} policy={} revision_required={}",
            status.target_ref,
            status.target_head,
            status.spec,
            status.policy,
            status.revision_required
        );
        let state = if status
            .blocked_reasons
            .iter()
            .any(|reason| reason.contains("unresolved execution status"))
        {
            "blocked"
        } else if status.validated {
            "validated"
        } else if status.eligible {
            "ready"
        } else {
            "blocked"
        };
        println!(
            "{id} {state}{}",
            if status.blocked_reasons.is_empty() {
                String::new()
            } else {
                format!(" — {}", status.blocked_reasons.join("; "))
            }
        );
    }
    println!("eligible: {}", plan.eligible_ids.join(","));
    println!("next: {}", plan.next.as_deref().unwrap_or("none"));
    println!(
        "state: {}",
        if plan.all_done {
            "all-done"
        } else if plan.next.is_none() {
            "no-ready"
        } else {
            "pending"
        }
    );
}

async fn run_reconcile(
    project_root: PathBuf,
    execution_id: String,
    codex_executable: PathBuf,
    reviewed_candidate_sha256: Option<String>,
) -> Outcome {
    let result =
        codex_orchestrator::execution::reconcile(codex_orchestrator::execution::ReconcileOptions {
            project_root,
            execution_id,
            codex_executable,
            reviewed_candidate_sha256,
        })
        .await?;
    println!("{result}");
    Ok(())
}

async fn run_validation(
    project_root: PathBuf,
    execution_id: String,
    reviewed_paths: Vec<String>,
    admit: bool,
) -> Outcome {
    if !admit {
        return Err("validate requires explicit --admit after reviewing the candidate diff".into());
    }
    let request = codex_orchestrator::validation::request_from_state(&project_root, &execution_id)?;
    match codex_orchestrator::validation::admit_validate_commit(
        &project_root,
        &request,
        codex_orchestrator::validation::Admission {
            admitted: true,
            reviewed_paths,
        },
    )
    .await?
    {
        codex_orchestrator::validation::ValidationOutcome::Validated {
            evidence_id,
            commit_head,
        } => {
            println!("outcome: validated");
            println!("evidence_id: {evidence_id}");
            println!("commit_head: {commit_head}");
            let project = codex_orchestrator::project::Project::load(&project_root)?;
            if project.config.workspace.strategy == "batch-worktree"
                && let Err(error) =
                    codex_orchestrator::publication::publish_task(&project_root, &request.task_id)
                        .await
            {
                return Err(Box::new(ExitSignal(
                    6,
                    format!("local validation preserved: {error}"),
                )));
            }
        }
    }
    Ok(())
}

fn run_sessions_inspection(root: PathBuf, task_id: String) -> Outcome {
    let project = codex_orchestrator::project::Project::load(&root)?;
    if !project.tasks.iter().any(|task| task.metadata.id == task_id) {
        return Err("unknown task ID".into());
    }
    let Some(state) = codex_orchestrator::state::RepositoryState::open_read_only(&project.root)?
    else {
        println!("no runner state database; no session records for {task_id}");
        return Ok(());
    };
    let executions = state.task_execution_ids(&task_id)?;
    if executions.is_empty() {
        println!("no session records for {task_id}");
        return Ok(());
    }
    for id in executions {
        if let Some(session) = state.recovery_context(&id)? {
            println!("execution_id: {}", session.execution_id);
            println!("status: {}", session.status);
            println!("workspace_id: {}", session.workspace_id);
            println!("workspace_path: {}", session.workspace_path);
            println!("initial_head: {}", session.initial_head);
            println!("task_revision_id: {}", session.task_revision_id);
            println!("runtime_session_id: {}", session.runtime_session_id);
            println!(
                "provider_session_id: {}",
                session.provider_session_id.as_deref().unwrap_or("unknown")
            );
            println!("attempt_id: {}", session.attempt_id);
            println!(
                "provider_turn_id: {}",
                session.provider_turn_id.as_deref().unwrap_or("unknown")
            );
            println!("runtime_status: {}", session.runtime_status);
            println!("turn_status: {}", session.turn_status);
        }
    }
    Ok(())
}

fn run_legacy_import(root: PathBuf, source: PathBuf) -> Outcome {
    let project = codex_orchestrator::project::Project::load(&root)?;
    let _lock = codex_orchestrator::state::RepositoryState::lock_repository(&project.root)?;
    if !source.is_file() {
        return Err(format!(
            "legacy source database is absent: {}; no data imported",
            source.display()
        )
        .into());
    }
    let mut state = codex_orchestrator::state::RepositoryState::open(&project.root)?;
    let summary = state.import_legacy(&source)?;
    println!(
        "legacy import {}: runs={} turns={} verified={} orphan_turns={} source={} source_sha256={} row_digest={} imported_at_ms={}",
        if summary.already_imported {
            "already present"
        } else {
            "complete"
        },
        summary.runs,
        summary.turns,
        summary.verified,
        summary.orphan_turns,
        summary.source_identity,
        summary.source_sha256,
        summary.row_digest,
        summary.imported_at
    );
    Ok(())
}

fn run_report(root: PathBuf, task: Option<String>, format: String) -> Outcome {
    let project = codex_orchestrator::project::Project::load(&root)?;
    let Some(state) = codex_orchestrator::state::RepositoryState::open_read_only(&project.root)?
    else {
        match format.as_str() {
            "json" => println!("[]"),
            "csv" => println!(
                "task_id,execution_id,status,created_at,updated_at,wall_time_ms,validation_time_ms,attempt_id,runtime_session_id,provider_session_id,provider_turn_id,input_tokens,cached_input_tokens,uncached_input_tokens,cache_hit_percent,output_tokens,reasoning_tokens,total_tokens,usage_completeness,validation_status,human_acceptance,provenance"
            ),
            _ => println!("no runner state database; read-only report is empty"),
        }
        return Ok(());
    };
    let rows = state.execution_summaries(task.as_deref())?;
    let legacy = state.legacy_imports()?;
    let legacy_runs = legacy_run_rows(&legacy, task.as_deref());
    match format.as_str() {
        "json" => println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"native_executions": rows, "legacy_runs":legacy_runs,"legacy_imports": legacy})
            )?
        ),
        "csv" => {
            println!(
                "task_id,execution_id,status,created_at,updated_at,wall_time_ms,validation_time_ms,attempt_id,runtime_session_id,provider_session_id,provider_turn_id,input_tokens,cached_input_tokens,uncached_input_tokens,cache_hit_percent,output_tokens,reasoning_tokens,total_tokens,usage_completeness,validation_status,human_acceptance,provenance"
            );
            for row in rows {
                let value = serde_json::to_value(row)?;
                let fields = [
                    "task_id",
                    "execution_id",
                    "status",
                    "created_at",
                    "updated_at",
                    "wall_time_ms",
                    "validation_time_ms",
                    "attempt_id",
                    "runtime_session_id",
                    "provider_session_id",
                    "provider_turn_id",
                    "input_tokens",
                    "cached_input_tokens",
                    "uncached_input_tokens",
                    "cache_hit_percent",
                    "output_tokens",
                    "reasoning_tokens",
                    "total_tokens",
                    "usage_completeness",
                    "validation_status",
                    "human_acceptance",
                    "provenance",
                ];
                println!(
                    "{}",
                    fields
                        .iter()
                        .map(|key| csv_cell(value.get(*key).unwrap_or(&serde_json::Value::Null)))
                        .collect::<Vec<_>>()
                        .join(",")
                );
            }
            for row in &legacy_runs {
                let fields = [
                    "task_id",
                    "execution_id",
                    "status",
                    "created_at",
                    "updated_at",
                    "wall_time_ms",
                    "validation_time_ms",
                    "attempt_id",
                    "runtime_session_id",
                    "provider_session_id",
                    "provider_turn_id",
                    "input_tokens",
                    "cached_input_tokens",
                    "uncached_input_tokens",
                    "cache_hit_percent",
                    "output_tokens",
                    "reasoning_tokens",
                    "total_tokens",
                    "usage_completeness",
                    "validation_status",
                    "human_acceptance",
                    "provenance",
                ];
                println!(
                    "{}",
                    fields
                        .iter()
                        .map(|key| csv_cell(row.get(*key).unwrap_or(&serde_json::Value::Null)))
                        .collect::<Vec<_>>()
                        .join(",")
                );
            }
        }
        _ => {
            for row in rows {
                println!(
                    "task={} execution={} status={} wall_ms={} validation_ms={:?} tokens(in/cached/uncached/out/reasoning/total)={:?}/{:?}/{:?}/{:?}/{:?}/{:?} cache_hit={:?}% usage={} acceptance={:?} provenance={}",
                    row.task_id,
                    row.execution_id,
                    row.status,
                    row.wall_time_ms,
                    row.validation_time_ms,
                    row.input_tokens,
                    row.cached_input_tokens,
                    row.uncached_input_tokens,
                    row.output_tokens,
                    row.reasoning_tokens,
                    row.total_tokens,
                    row.cache_hit_percent,
                    row.usage_completeness,
                    row.human_acceptance,
                    row.provenance
                );
            }
            for row in &legacy_runs {
                println!(
                    "legacy task={} run={} status={} input={} cached={} output={} usage={} provenance={}",
                    row["task_id"],
                    row["execution_id"],
                    row["status"],
                    row["input_tokens"],
                    row["cached_input_tokens"],
                    row["output_tokens"],
                    row["usage_completeness"],
                    row["provenance"]
                );
            }
        }
    }
    Ok(())
}

fn legacy_run_rows(
    imports: &[codex_orchestrator::state::LegacyImportSummary],
    task: Option<&str>,
) -> Vec<serde_json::Value> {
    use serde_json::{Value, json};
    let mut rows = Vec::new();
    for entry in imports {
        for run in entry.rows["runs"].as_array().into_iter().flatten() {
            if task.is_some_and(|id| run["task"].as_str() != Some(id)) {
                continue;
            }
            let turns: Vec<_> = entry.rows["turns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| t["run_id"] == run["id"])
                .collect();
            let sum = |key: &str| -> Option<i64> {
                if turns.is_empty() {
                    return None;
                }
                turns
                    .iter()
                    .try_fold(0i64, |acc, t| acc.checked_add(t[key].as_i64()?))
            };
            let input = sum("input_tokens");
            let cached = sum("cached_input_tokens");
            let millis = |v: &Value| {
                v.as_f64()
                    .filter(|v| v.is_finite())
                    .map(|v| (v * 1000.0).round() as i64)
            };
            let started = millis(&run["started"]);
            let ended = millis(&run["ended"]);
            rows.push(json!({"task_id":run["task"],"execution_id":format!("legacy:{}:{}",entry.row_digest,run["id"]),"status":run["result"],"created_at":started,"updated_at":ended,"wall_time_ms":started.zip(ended).map(|(a,b)|b.saturating_sub(a)),"validation_time_ms":millis(&run["validation_seconds"]),"provider_session_id":run["session"],"input_tokens":input,"cached_input_tokens":cached,"uncached_input_tokens":input.zip(cached).and_then(|(a,b)|a.checked_sub(b).filter(|n|*n>=0)),"cache_hit_percent":input.zip(cached).filter(|(a,b)|*a>0&&*b<=*a).map(|(a,b)|b as f64*100.0/a as f64),"output_tokens":sum("output_tokens"),"reasoning_tokens":sum("reasoning_output_tokens"),"total_tokens":null,"usage_completeness":"partial","validation_status":null,"human_acceptance":null,"provenance":format!("legacy {}",entry.source_identity)}));
        }
    }
    rows
}

fn csv_cell(value: &serde_json::Value) -> String {
    let raw = if value.is_null() {
        String::new()
    } else if let Some(s) = value.as_str() {
        s.to_owned()
    } else {
        value.to_string()
    };
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw
    }
}

fn run_logs(root: PathBuf, execution: Option<String>, task: Option<String>, limit: i64) -> Outcome {
    // Keep logs readable when the task queue is malformed or absent.
    if root.join("orchestrator.toml").try_exists()? {
        codex_orchestrator::project::ProjectConfig::require_single_repository(&root)?;
    }
    let Some(state) = codex_orchestrator::state::RepositoryState::open_read_only(root)? else {
        println!("no runner state database; no logs");
        return Ok(());
    };
    for event in state.recent_events(execution.as_deref(), task.as_deref(), limit)? {
        println!(
            "{} {} {} execution={} task={} attempt={:?} session={:?} provider_session={:?} turn={:?} detail={}",
            event.created_at,
            event.phase,
            event.outcome,
            event.execution_id,
            event.task_id,
            event.attempt_id,
            event.runtime_session_id,
            event.provider_session_id,
            event.provider_turn_id,
            event.detail.as_deref().unwrap_or("unknown")
        );
    }
    Ok(())
}

fn run_inspection(root: PathBuf, action: Option<TaskAction>) -> Outcome {
    use codex_orchestrator::project::Project;
    let project = match action {
        Some(TaskAction::Status | TaskAction::Plan) => Project::load(root)?,
        _ => Project::inspect(root)?,
    };
    if let Some(repos) = &project.inventory {
        println!("mode=inspection-only");
        if action.is_none() {
            for (name, repo) in repos {
                print!(
                    "repository={name} path={} head={}",
                    repo.path.display(),
                    repo.head
                );
                if let Some(pin) = &repo.gitlink {
                    print!(" gitlink={pin} drift={}", pin != &repo.head);
                }
                println!();
            }
        }
    }
    match action {
        None => println!(
            "schema_version={} root={} tasks_dir={} base_branch={} remote={} workspace={} network={} approval_mode={} default_model={} default_effort={} tasks={}",
            project.config.schema_version,
            project.root.display(),
            project.config.tasks_dir,
            project.config.base_branch,
            project.config.remote,
            project.config.workspace.strategy,
            project.config.policy.network,
            project.config.policy.approval_mode,
            project.config.defaults.model,
            project.config.defaults.effort,
            project.tasks.len()
        ),
        Some(TaskAction::Check { .. }) => unreachable!(),
        Some(TaskAction::List) => {
            for task in &project.tasks {
                println!(
                    "{} {} sha256:{}",
                    task.metadata.id,
                    task.path.file_name().unwrap_or_default().to_string_lossy(),
                    task.sha256
                );
            }
        }
        Some(TaskAction::Show { id, model, effort }) => {
            let task = project
                .tasks
                .iter()
                .find(|t| t.metadata.id == id)
                .ok_or("unknown task ID")?;
            let effective = project.effective(task, model.as_deref(), effort.as_deref())?;
            println!(
                "id={} sha256={} model={} effort={} network={} approval_mode={}",
                id,
                task.sha256,
                effective.model,
                effective.effort,
                effective.network,
                effective.approval_mode
            );
            let scope = codex_orchestrator::repositories::Scope::resolve(
                &task.metadata,
                project.inventory.as_ref(),
            )?;
            println!("targets={:?} context={:?}", scope.targets, scope.context);
            if project.inventory.is_none() && project.config.workspace.strategy == "batch-worktree"
            {
                println!(
                    "branch=batch/{}",
                    task.metadata.batch_key().to_ascii_lowercase()
                );
            }
            println!("preflight={:?}", effective.preflight);
            for check in &task.metadata.acceptance {
                println!(
                    "criterion={:?} command={:?}",
                    check.criterion, check.command
                );
            }
            println!(
                "validation_inputs={:?}",
                project.config.commands.validation_inputs
            );
            println!("validation={:?}", effective.validation);
        }
        Some(TaskAction::Status | TaskAction::Plan) => {
            let repository = codex_orchestrator::workspace::GitRepository::discover(&project.root)?;
            let branch_output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repository.root)
                .args(["branch", "--show-current"])
                .output()?;
            if !branch_output.status.success() {
                return Err("git branch --show-current failed while planning".into());
            }
            let branch = String::from_utf8(branch_output.stdout)?.trim().to_owned();
            let store = codex_orchestrator::scheduler::EvidenceStore::open(&repository.root)?;
            let planning_branch = (project.config.workspace.strategy == "existing-checkout"
                && !branch.is_empty())
            .then_some(branch.as_str());
            let plan = codex_orchestrator::scheduler::plan(
                &project,
                &repository.root,
                planning_branch,
                &store,
            )?;
            print_plan(&plan);
        }
    }
    Ok(())
}

#[cfg(test)]
mod report_tests {
    use super::csv_cell;
    #[test]
    fn csv_escapes_quotes_commas_and_line_breaks_and_keeps_null_empty() {
        assert_eq!(csv_cell(&serde_json::json!("a,\"b\n")), "\"a,\"\"b\n\"");
        assert_eq!(csv_cell(&serde_json::Value::Null), "");
    }
}
