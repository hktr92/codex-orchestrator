use codex_orchestrator::{
    codex::{ApprovalMode, CodexAdapter, RuntimeEvent, RuntimePolicy, ThreadId},
    controls,
};
use std::{path::PathBuf, time::Duration};

#[tokio::main]
async fn main() {
    if let Err(error) = run(std::env::args().skip(1).collect()).await {
        eprintln!("agent: {error}");
        std::process::exit(2);
    }
}

async fn run(args: Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    if args.first().map(String::as_str) != Some("agent") {
        println!(
            "codex-orchestrator {}\nUsage: agent doctor|models|probe [options]",
            codex_orchestrator::VERSION
        );
        return Ok(());
    }
    let command = args.get(1).map(String::as_str).unwrap_or("help");
    if command == "help" || command == "--help" {
        println!(
            "codex-orchestrator {}\nagent doctor|models|probe [--live-turn --workspace DIR --model MODEL [--resume-thread ID] [--network]]",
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
                    "effective interactive policy: sandbox=workspace-write approvals=on-request network=off (explicit opt-in only)"
                );
                println!(
                    "effective unattended policy: sandbox=workspace-write approvals=never network=off (explicit opt-in only)"
                );
                println!("experimental API: disabled");
                println!(
                    "rate limits: {}",
                    capabilities
                        .rate_limits
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?
                        .unwrap_or_else(|| format!(
                            "unavailable ({})",
                            capabilities
                                .rate_limit_reason
                                .as_deref()
                                .unwrap_or("unknown")
                        ))
                );
                println!(
                    "account: {}",
                    capabilities
                        .account
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?
                        .unwrap_or_else(|| format!(
                            "unavailable ({})",
                            capabilities.account_reason.as_deref().unwrap_or("unknown")
                        ))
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
            let policy = RuntimePolicy {
                mode: ApprovalMode::Unattended,
                network_access: args.iter().any(|a| a == "--network"),
                cwd: workspace.clone(),
                model,
            };
            let mut config = controls::default_config(&executable, workspace);
            config.request_timeout = Duration::from_secs(60);
            let mut adapter = CodexAdapter::connect(config, policy.clone()).await?;
            if let Some(thread) = value("--resume-thread") {
                adapter.resume_thread(ThreadId(thread)).await?;
            } else {
                adapter.start_thread().await?;
            }
            let thread = adapter
                .thread_id()
                .cloned()
                .ok_or("thread identity unavailable")?;
            let turn = adapter
                .start_turn("Please respond with the single word: ready", None, None)
                .await?;
            println!("thread_id: {}\nturn_id: {}", thread.0, turn.0);
            println!(
                "effective policy returned by server: {}",
                serde_json::to_string(
                    adapter
                        .effective_policy()
                        .ok_or("effective policy unavailable")?
                )?
            );
            let terminal = loop {
                tokio::select! {
                    signal = tokio::signal::ctrl_c() => {
                        signal?;
                        let outcome = adapter.shutdown().await;
                        println!(
                            "shutdown: interrupt_request_accepted={} terminal_status={:?}",
                            outcome.interrupt_request_accepted,
                            outcome.terminal_status
                        );
                        return Ok(());
                    }
                    event = tokio::time::timeout(Duration::from_secs(180), adapter.next_event()) => {
                        match event {
                            Ok(Ok(Some(RuntimeEvent::Completed(result)))) => break result,
                            Ok(Ok(Some(RuntimeEvent::Usage { thread_id, turn_id, usage }))) => {
                                println!("usage: thread={} turn={} {}", thread_id.0, turn_id.0, serde_json::to_string(&usage)?);
                            }
                            Ok(Ok(Some(RuntimeEvent::ServerRequest(request)))) => {
                                eprintln!("unattended request denied: {} params={}", request.method, serde_json::to_string(&request.params)?);
                                let decision = match request.method.as_str() {
                                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => codex_orchestrator::controls::RequestDecision::Decline,
                                    "item/tool/requestUserInput" => {
                                        eprintln!("BLOCKED: live smoke requires human input; request cancelled");
                                        codex_orchestrator::controls::RequestDecision::Cancel
                                    }
                                    _ => {
                                        eprintln!("BLOCKED: unsupported server request; task progress is unknown");
                                        codex_orchestrator::controls::RequestDecision::Cancel
                                    }
                                };
                                adapter.answer_server_request(request, decision).await?;
                            }
                            Ok(Ok(Some(RuntimeEvent::UnknownAdditive { method, raw })))
                                if method == "account/rateLimits/updated" =>
                            {
                                println!("rate-limit update: {}", serde_json::to_string(&raw)?);
                            }
                            Ok(Ok(Some(RuntimeEvent::UnknownCritical { method, .. }))) => {
                                eprintln!("unsupported critical event: {method}");
                            }
                            Ok(Ok(Some(_))) => {}
                            Ok(Ok(None)) => {
                                let outcome = adapter.shutdown().await;
                                return Err(format!("connection ended before authoritative terminal result; shutdown evidence: {outcome:?}").into());
                            }
                            Ok(Err(error)) => return Err(error.into()),
                            Err(_) => {
                                let outcome = adapter.shutdown().await;
                                return Err(format!("live turn timed out; remote status unknown; shutdown evidence: {outcome:?}").into());
                            }
                        }
                    }
                }
            };
            println!("terminal status: {:?}", terminal.status);
            adapter.shutdown().await;
        }
        _ => return Err("expected doctor, models or probe".into()),
    }
    Ok(())
}
