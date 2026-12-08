use std::{path::PathBuf, process::Command, time::SystemTime};

fn workspace() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "b0-cli-fixture-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    path
}

fn invoke(mode: &str, live: bool) -> std::process::Output {
    let temp = workspace();
    let mut command = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"));
    command
        .args(["agent", "probe"])
        .arg("--codex")
        .arg(env!("CARGO_BIN_EXE_fake_app_server"))
        .env("FAKE_APP_SERVER_MODE", mode);
    if live {
        command
            .arg("--live-turn")
            .arg("--workspace")
            .arg(&temp)
            .args(["--model", "fixture-model"]);
        if matches!(mode, "cli-requests" | "cli-input") {
            command.arg("--interactive");
        }
    }
    let output = command.output().unwrap();
    std::fs::remove_dir_all(temp).unwrap();
    output
}

#[test]
fn default_probe_stays_non_model_and_completed_turn_is_the_only_success() {
    let probe = invoke("cli-completed", false);
    assert!(probe.status.success());
    assert!(String::from_utf8_lossy(&probe.stdout).contains("non-model compatibility probe"));

    let completed = invoke("cli-completed", true);
    assert_eq!(completed.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&completed.stdout).contains("terminal status: Completed"));

    let failed = invoke("cli-failed", true);
    assert_eq!(failed.status.code(), Some(2));
    let interrupted = invoke("cli-interrupted", true);
    assert_eq!(interrupted.status.code(), Some(3));
    let unknown = invoke("cli-unknown", true);
    assert_eq!(unknown.status.code(), Some(4));
    let malformed = invoke("cli-invalid", true);
    assert_eq!(malformed.status.code(), Some(4));

    let non_tty = invoke("cli-requests", true);
    assert_eq!(non_tty.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&non_tty.stderr).contains("a terminal is unavailable"));
    let non_tty_input = invoke("cli-input", true);
    assert_eq!(non_tty_input.status.code(), Some(5));
    assert!(String::from_utf8_lossy(&non_tty_input.stderr).contains("a terminal is unavailable"));
}

#[test]
fn report_command_without_state_is_empty_and_read_only() {
    let root = workspace();
    assert!(
        Command::new("git")
            .args(["init", "-q", "--initial-branch=main"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success()
    );
    std::fs::create_dir(root.join("tasks")).unwrap();
    std::fs::write(root.join("orchestrator.toml"),"schema_version=1\ntasks_dir=\"tasks\"\nbase_branch=\"main\"\nremote=\"origin\"\n[workspace]\nstrategy=\"existing-checkout\"\n[defaults]\nmodel=\"fixture-model\"\neffort=\"medium\"\n[policy]\nnetwork=false\napproval_mode=\"never\"\n[commands]\npreflight=[]\nvalidation=[[\"/bin/true\"]]\n[runtime]\nstartup_timeout_seconds=5\nrequest_timeout_seconds=5\nshutdown_timeout_seconds=2\n").unwrap();
    std::fs::write(root.join("tasks/B1-0001.md"),"---\n{\"id\":\"B1-0001\",\"codex\":{},\"depends_on\":[],\"preflight\":[],\"validation\":[[\"/bin/true\"]]}\n---\nFixture.\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
        .args(["report", "--root"])
        .arg(&root)
        .args(["--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "[]");
    assert!(!root.join(".git/orchestrator-task-state").exists());
    std::fs::remove_dir_all(root).unwrap();
}
