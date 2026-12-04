use std::process::Command;

#[test]
fn binary_identifies_itself_as_a_scaffold() {
    let output = Command::new(env!("CARGO_BIN_EXE_codex-orchestrator"))
        .output()
        .expect("run bootstrap binary");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert!(stdout.contains("bootstrap scaffold"));
    assert!(stdout.contains(codex_orchestrator::VERSION));
}
