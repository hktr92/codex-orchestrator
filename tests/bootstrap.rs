use std::process::Command;

#[test]
fn binary_exposes_explicit_agent_diagnostics() {
    let output = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
        .args(["agent", "--help"])
        .output()
        .expect("run diagnostics help");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert!(stdout.contains("doctor|models|probe"));
    assert!(stdout.contains(codex_orchestrator::VERSION));
}

#[test]
fn live_probe_requires_explicit_workspace_before_any_runtime_start() {
    let output = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
        .args(["agent", "probe", "--live-turn"])
        .output()
        .expect("run guarded live probe");
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 error output");
    assert!(stderr.contains("--live-turn requires --workspace"));
}
