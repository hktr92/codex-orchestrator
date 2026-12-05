use codex_orchestrator::{
    codex::{
        ApprovalMode, CodexAdapter, RequestDecision, RuntimeEvent, RuntimePolicy, ThreadId,
        UserInputAnswer, UserInputResponse,
    },
    controls,
};
use std::{
    future::Future,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
    time::Duration,
};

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
    if let Err(error) = run(std::env::args().skip(1).collect()).await {
        eprintln!("agent: {error}");
        let code = error
            .downcast_ref::<ExitSignal>()
            .map_or(2, |signal| signal.0);
        std::process::exit(code);
    }
}

async fn run(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    if args.first().map(String::as_str) == Some("run") {
        return run_task(&args).await;
    }
    if args.first().map(String::as_str) == Some("validate") {
        return run_validation(&args).await;
    }
    if matches!(args.first().map(String::as_str), Some("project" | "tasks")) {
        return run_inspection(&args);
    }
    if args.first().map(String::as_str) != Some("agent") {
        println!(
            "codex-orchestrator {}\nUsage: run --task ID | validate --execution ID --admit --scope PATH | agent doctor|models|probe [options]",
            codex_orchestrator::VERSION
        );
        return Ok(());
    }
    let command = args.get(1).map(String::as_str).unwrap_or("help");
    if command == "help" || command == "--help" {
        println!(
            "codex-orchestrator {}\nagent doctor|models|probe [--live-turn --workspace DIR --model MODEL [--resume-thread ID] [--network] [--interactive]]\nexit codes: 0 completed, 2 failed/operational error, 3 confirmed interrupted, 4 unknown outcome",
            codex_orchestrator::VERSION
        );
        return Ok(());
    }
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let executable = value("--codex").unwrap_or_else(|| "codex".into());
    let cwd = std::env::current_dir()?;
    let config = controls::default_config(&executable, &cwd);
    match command {
        "doctor" | "models" => {
            let version = controls::installed_version(&executable)?;
            let (compatibility, capabilities) =
                controls::check_compatibility(config, version).await?;
            if command == "doctor" {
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
        "probe" => {
            if !args.iter().any(|a| a == "--live-turn") {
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
            let workspace = PathBuf::from(value("--workspace").ok_or(
                "--live-turn requires --workspace pointing to an isolated disposable directory",
            )?);
            let model = value("--model").ok_or("--live-turn requires --model from agent models")?;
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
            if value("--resume-thread").is_none()
                && std::fs::read_dir(&canonical_workspace)?.next().is_some()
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
            let interactive = args.iter().any(|a| a == "--interactive");
            let policy = RuntimePolicy {
                mode: if interactive {
                    ApprovalMode::Interactive
                } else {
                    ApprovalMode::Unattended
                },
                network_access: args.iter().any(|a| a == "--network"),
                cwd: workspace.clone(),
                model,
            };
            let mut config = controls::default_config(&executable, workspace);
            config.request_timeout = Duration::from_secs(60);
            let mut adapter = CodexAdapter::connect(config, policy.clone()).await?;
            let session = if let Some(thread) = value("--resume-thread") {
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
        _ => return Err("expected doctor, models or probe".into()),
    }
    Ok(())
}

async fn run_task(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let value = |name: &str| {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|index| args.get(index + 1))
            .cloned()
    };
    let project_root = value("--root")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let task_id = value("--task").ok_or("run requires --task ID")?;
    let codex_executable = value("--codex")
        .map(PathBuf::from)
        .unwrap_or_else(|| "codex".into());
    let report = codex_orchestrator::execution::run(codex_orchestrator::execution::RunOptions {
        project_root,
        task_id,
        codex_executable,
        interactive: args.iter().any(|arg| arg == "--interactive"),
    })
    .await?;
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

async fn run_validation(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if !args.iter().any(|arg| arg == "--admit") {
        return Err("validate requires explicit --admit after reviewing the candidate diff".into());
    }
    let value = |name: &str| {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|index| args.get(index + 1))
            .cloned()
    };
    let project_root = value("--root")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let execution_id = value("--execution").ok_or("validate requires --execution ID")?;
    let request = codex_orchestrator::validation::request_from_state(&project_root, &execution_id)?;
    let reviewed_paths = args
        .windows(2)
        .filter(|pair| pair[0] == "--scope")
        .map(|pair| pair[1].clone())
        .collect();
    match codex_orchestrator::validation::admit_validate_commit(
        project_root,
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
        }
        codex_orchestrator::validation::ValidationOutcome::NoChanges => {
            println!("outcome: no-changes");
        }
    }
    Ok(())
}

fn run_inspection(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use codex_orchestrator::project::Project;
    let command = args.first().map(String::as_str).unwrap_or("help");
    let action = args.get(1).map(String::as_str).unwrap_or("help");
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if action == "help" || action == "--help" {
        println!(
            "project show [--root DIR] | tasks list [--root DIR] | tasks show ID [--root DIR] [--model MODEL] [--effort EFFORT]"
        );
        return Ok(());
    }
    let root = value("--root")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let project = Project::load(root)?;
    match (command, action) {
        ("project", "show") => println!(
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
        ("tasks", "list") => {
            for task in &project.tasks {
                println!(
                    "{} {} sha256:{}",
                    task.metadata.id,
                    task.path.file_name().unwrap_or_default().to_string_lossy(),
                    task.sha256
                );
            }
        }
        ("tasks", "show") => {
            let id = args.get(2).ok_or("tasks show requires task ID")?;
            let task = project
                .tasks
                .iter()
                .find(|t| t.metadata.id == *id)
                .ok_or("unknown task ID")?;
            let effective = project.effective(
                task,
                value("--model").as_deref(),
                value("--effort").as_deref(),
            )?;
            println!(
                "id={} sha256={} model={} effort={} network={} approval_mode={}",
                id,
                task.sha256,
                effective.model,
                effective.effort,
                effective.network,
                effective.approval_mode
            );
            println!("preflight={:?}", effective.preflight);
            println!("validation={:?}", effective.validation);
        }
        _ => return Err("expected project show or tasks list|show".into()),
    }
    Ok(())
}

async fn interactive_decision(request: &codex_orchestrator::ServerRequest) -> RequestDecision {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!("interactive request cancelled: a terminal is unavailable");
        return RequestDecision::Cancel;
    }
    match request.method.as_str() {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            eprintln!(
                "approval request: method={} item_id={}",
                request.method,
                request
                    .params
                    .get("itemId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown")
            );
            if let Some(command) = request
                .params
                .get("command")
                .and_then(serde_json::Value::as_str)
            {
                eprintln!("command: {command}");
            }
            if let Some(cwd) = request
                .params
                .get("cwd")
                .and_then(serde_json::Value::as_str)
            {
                eprintln!("working directory: {cwd}");
            }
            match prompt_line("Accept this request? [y]es/[n]o/[c]ancel: ")
                .await
                .as_deref()
            {
                Some("y" | "yes") => RequestDecision::Accept,
                Some("n" | "no") => RequestDecision::Decline,
                _ => RequestDecision::Cancel,
            }
        }
        "item/tool/requestUserInput" => {
            let Some(questions) = request
                .params
                .get("questions")
                .and_then(serde_json::Value::as_array)
            else {
                return RequestDecision::Cancel;
            };
            let mut answers = std::collections::BTreeMap::new();
            for question in questions {
                let Some(id) = question.get("id").and_then(serde_json::Value::as_str) else {
                    return RequestDecision::Cancel;
                };
                eprintln!(
                    "{}: {}",
                    question
                        .get("header")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(id),
                    question
                        .get("question")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                );
                if let Some(options) = question
                    .get("options")
                    .and_then(serde_json::Value::as_array)
                {
                    for option in options {
                        if let Some(label) = option.get("label").and_then(serde_json::Value::as_str)
                        {
                            eprintln!("  {label}");
                        }
                    }
                }
                let Some(answer) = prompt_line("Answer (empty cancels): ")
                    .await
                    .filter(|answer| !answer.trim().is_empty())
                else {
                    return RequestDecision::Cancel;
                };
                answers.insert(
                    id.to_owned(),
                    UserInputAnswer {
                        answers: vec![answer],
                    },
                );
            }
            RequestDecision::UserInput(UserInputResponse { answers })
        }
        _ => {
            eprintln!("unsupported server request cancelled: {}", request.method);
            RequestDecision::Cancel
        }
    }
}

async fn prompt_line(prompt: &'static str) -> Option<String> {
    wait_for_input(Duration::from_secs(60), async move {
        tokio::task::spawn_blocking(move || prompt_line_bounded(prompt))
            .await
            .ok()?
    })
    .await
}

async fn wait_for_input<F>(wait: Duration, input: F) -> Option<String>
where
    F: Future<Output = Option<String>>,
{
    tokio::time::timeout(wait, input).await.ok().flatten()
}

#[cfg(unix)]
fn prompt_line_bounded(prompt: &str) -> Option<String> {
    use std::{
        os::fd::AsRawFd,
        os::raw::{c_int, c_short},
        time::Instant,
    };
    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    }
    const POLLIN: c_short = 1;

    eprint!("{prompt}");
    let _ = io::stderr().flush();
    let stdin = io::stdin();
    let fd = stdin.as_raw_fd();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut line = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let millis = remaining.as_millis().clamp(1, 1000) as c_int;
        let mut descriptor = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        // poll only waits for input readiness; reading happens only after the descriptor is ready.
        let ready = unsafe { poll(&mut descriptor, 1, millis) };
        if ready < 0 {
            return None;
        }
        if ready == 0 {
            continue;
        }
        let mut byte = [0u8; 1];
        if io::stdin().read_exact(&mut byte).is_err() {
            return None;
        }
        if byte[0] == b'\n' {
            break;
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
        if line.len() > 64 * 1024 {
            return None;
        }
    }
    String::from_utf8(line)
        .ok()
        .map(|line| line.trim().to_owned())
}

#[cfg(not(unix))]
fn prompt_line_bounded(_prompt: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::wait_for_input;
    use std::{future, time::Duration};

    #[tokio::test]
    async fn timed_out_interactive_input_resolves_to_cancel() {
        let answer = wait_for_input(Duration::from_millis(5), future::pending()).await;
        assert_eq!(answer, None);
    }
}
