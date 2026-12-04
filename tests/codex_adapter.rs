use codex_orchestrator::{
    TransportConfig,
    codex::{
        AdapterError, ApprovalMode, CodexAdapter, RuntimeEvent, RuntimePolicy, ThreadId, TurnStatus,
    },
};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

fn policy(mode: ApprovalMode, network_access: bool) -> RuntimePolicy {
    RuntimePolicy {
        mode,
        network_access,
        cwd: std::env::current_dir().unwrap(),
        model: "fixture-model".into(),
    }
}
fn config(mode: &str) -> TransportConfig {
    let mut c = TransportConfig::new(
        env!("CARGO_BIN_EXE_fake_app_server"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    );
    c.args.push(format!("--mode={mode}"));
    c.request_timeout = Duration::from_secs(2);
    c
}

#[tokio::test]
async fn starts_reads_and_resumes_the_explicit_same_thread_under_both_policies() {
    for (mode, network) in [
        (ApprovalMode::Interactive, false),
        (ApprovalMode::Unattended, true),
    ] {
        let mut adapter = CodexAdapter::connect(config("adapter"), policy(mode, network))
            .await
            .unwrap();
        let thread = adapter.start_thread().await.unwrap();
        assert_eq!(thread, ThreadId("thr_fixture".into()));
        assert_eq!(
            adapter.effective_policy().unwrap()["sandbox"]["networkAccess"],
            network
        );
        assert_eq!(
            adapter.read_thread(&thread).await.unwrap()["thread"]["id"],
            thread.0
        );
        adapter.shutdown().await;

        let mut resumed = CodexAdapter::connect(config("adapter"), policy(mode, network))
            .await
            .unwrap();
        resumed.resume_thread(thread.clone()).await.unwrap();
        assert_eq!(resumed.thread_id(), Some(&thread));
        assert_eq!(
            resumed.effective_policy().unwrap()["approvalPolicy"],
            match mode {
                ApprovalMode::Interactive => "on-request",
                ApprovalMode::Unattended => "never",
            }
        );
        resumed.shutdown().await;
    }
}

#[tokio::test]
async fn rejects_mismatched_resume_identity_and_policy() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-mismatch"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    let error = adapter
        .resume_thread(ThreadId("thr_expected".into()))
        .await
        .unwrap_err();
    assert!(matches!(error, AdapterError::IdentityMismatch { .. }));
    adapter.shutdown().await;
}

#[tokio::test]
async fn maps_stream_usage_duplicates_missing_fields_and_authoritative_terminal_status() {
    let mut adapter =
        CodexAdapter::connect(config("adapter"), policy(ApprovalMode::Interactive, false))
            .await
            .unwrap();
    adapter.start_thread().await.unwrap();
    assert_eq!(
        adapter
            .start_turn(
                "synthetic prompt",
                Some("medium"),
                Some(json!({"type":"object"}))
            )
            .await
            .unwrap()
            .0,
        "turn_fixture"
    );
    assert!(matches!(
        adapter.next_event().await.unwrap(),
        Some(RuntimeEvent::Message { .. })
    ));
    let first = adapter.next_event().await.unwrap().unwrap();
    let second = adapter.next_event().await.unwrap().unwrap();
    for usage in [first, second] {
        let RuntimeEvent::Usage { usage, .. } = usage else {
            panic!("expected usage snapshot");
        };
        assert_eq!(usage.last.as_ref().unwrap().input_tokens, Some(10));
        assert_eq!(usage.last.as_ref().unwrap().cached_input_tokens, None);
        assert_eq!(usage.total.as_ref().unwrap().total_tokens, Some(13));
    }
    let Some(RuntimeEvent::Completed(result)) = adapter.next_event().await.unwrap() else {
        panic!("expected completion");
    };
    assert_eq!(result.status, TurnStatus::Completed);
    adapter.shutdown().await;
}

#[tokio::test]
async fn failed_and_interrupted_are_distinct_and_uncertain_start_is_not_replayed() {
    for (mode, expected) in [
        ("adapter-failed", TurnStatus::Failed),
        ("adapter-interrupted", TurnStatus::Interrupted),
    ] {
        let mut adapter =
            CodexAdapter::connect(config(mode), policy(ApprovalMode::Interactive, false))
                .await
                .unwrap();
        adapter.start_thread().await.unwrap();
        adapter.start_turn("prompt", None, None).await.unwrap();
        let result = loop {
            if let Some(RuntimeEvent::Completed(result)) = adapter.next_event().await.unwrap() {
                break result;
            }
        };
        assert_eq!(result.status, expected);
        adapter.shutdown().await;
    }
    let mut adapter = CodexAdapter::connect(
        config("adapter-disconnect"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    assert!(matches!(
        adapter.start_turn("prompt", None, None).await,
        Err(AdapterError::UnknownOutcome(_))
    ));
    assert_eq!(adapter.thread_id().unwrap().0, "thr_fixture");
    adapter.shutdown().await;
}

#[tokio::test]
async fn steers_and_interrupts_only_the_active_correlated_turn() {
    let mut adapter = CodexAdapter::connect(
        config("turn-controls"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    let turn = adapter.start_turn("initial", None, None).await.unwrap();
    assert!(adapter.start_turn("overlap", None, None).await.is_err());
    adapter.steer_active("continue with detail").await.unwrap();
    adapter.interrupt_active().await.unwrap();
    let event = adapter.next_event().await.unwrap().unwrap();
    let RuntimeEvent::Completed(result) = event else {
        panic!("expected terminal interruption event");
    };
    assert_eq!(result.id, turn);
    assert_eq!(result.status, TurnStatus::Interrupted);
    adapter.shutdown().await;
}

#[tokio::test]
async fn refuses_a_known_effective_policy_mismatch() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-policy-mismatch"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    assert!(matches!(
        adapter.start_thread().await,
        Err(AdapterError::PolicyConflict(_))
    ));
    adapter.shutdown().await;
}

#[tokio::test]
async fn shutdown_reports_interrupt_ack_separately_from_terminal_evidence() {
    let mut adapter = CodexAdapter::connect(
        config("turn-controls"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    adapter.start_turn("initial", None, None).await.unwrap();
    let outcome = adapter.shutdown().await;
    assert!(outcome.interrupt_request_accepted);
    assert_eq!(outcome.terminal_status, Some(TurnStatus::Interrupted));

    let mut adapter = CodexAdapter::connect(
        config("turn-controls-no-terminal"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    adapter.start_turn("initial", None, None).await.unwrap();
    let outcome = adapter.shutdown().await;
    assert!(outcome.interrupt_request_accepted);
    assert_eq!(outcome.terminal_status, None);
}
