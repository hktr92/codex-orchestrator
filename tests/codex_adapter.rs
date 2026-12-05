use codex_orchestrator::{
    ServerRequest, TransportConfig,
    codex::{
        AdapterError, ApprovalMode, CodexAdapter, RequestDecision, RuntimeEvent, RuntimePolicy,
        ThreadId, TurnStatus, UserInputAnswer, UserInputResponse,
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
    assert!(matches!(
        adapter.start_turn("must not retry", None, None).await,
        Err(AdapterError::UnknownOutcome(_))
    ));
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected fake server's actual start request count");
    };
    assert_eq!(raw["count"], 1);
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
async fn refuses_missing_or_unexpected_effective_workspace_controls() {
    for mode in [
        "adapter-cwd-mismatch",
        "adapter-roots-mismatch",
        "adapter-policy-missing",
    ] {
        let mut adapter =
            CodexAdapter::connect(config(mode), policy(ApprovalMode::Interactive, false))
                .await
                .unwrap();
        assert!(
            matches!(
                adapter.start_thread().await,
                Err(AdapterError::PolicyConflict(_))
            ),
            "{mode}"
        );
        assert!(
            adapter.start_thread().await.is_err(),
            "uncertain start must not be replayed for {mode}"
        );
        adapter.shutdown().await;
    }
}

#[tokio::test]
async fn recognizes_lifecycle_notifications_and_keeps_bad_terminal_evidence_unresolved() {
    let mut lifecycle = CodexAdapter::connect(
        config("adapter-lifecycle"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    lifecycle.start_thread().await.unwrap();
    lifecycle.start_turn("prompt", None, None).await.unwrap();
    let mut saw = Vec::new();
    loop {
        match lifecycle.next_event().await {
            Ok(Some(RuntimeEvent::Metadata { method, .. })) => saw.push(method),
            Ok(Some(RuntimeEvent::Completed(result))) => {
                assert_eq!(result.status, TurnStatus::Completed);
                break;
            }
            Ok(Some(_)) => {}
            _ => panic!("unexpected lifecycle event"),
        }
    }
    assert_eq!(
        saw,
        [
            "thread/started",
            "turn/started",
            "item/started",
            "item/completed"
        ]
    );
    lifecycle.shutdown().await;

    for mode in [
        "adapter-terminal-missing-thread",
        "adapter-terminal-missing-turn",
        "adapter-terminal-invalid-status",
        "adapter-terminal-wrong-thread",
    ] {
        let mut adapter =
            CodexAdapter::connect(config(mode), policy(ApprovalMode::Interactive, false))
                .await
                .unwrap();
        adapter.start_thread().await.unwrap();
        adapter.start_turn("prompt", None, None).await.unwrap();
        let mut error_seen = false;
        for _ in 0..5 {
            match adapter.next_event().await {
                Err(_) => {
                    error_seen = true;
                    break;
                }
                Ok(Some(_)) => {}
                _ => panic!("expected malformed terminal"),
            }
        }
        assert!(error_seen, "{mode}");
        assert!(
            adapter
                .start_turn("must not overlap", None, None)
                .await
                .is_err(),
            "{mode}"
        );
        drop(adapter);
    }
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

#[tokio::test]
async fn unattended_policy_overrides_permissive_decisions_and_correlates_requests() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-requests"),
        policy(ApprovalMode::Unattended, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    adapter.start_turn("prompt", None, None).await.unwrap();

    assert!(matches!(
        adapter.answer_server_request(
            ServerRequest { id: json!("forged"), method: "item/commandExecution/requestApproval".into(), params: json!({"itemId":"forged","threadId":"thr_fixture","turnId":"turn_fixture"}) },
            RequestDecision::Accept,
        ).await,
        Err(AdapterError::Malformed(_))
    ));

    let Some(RuntimeEvent::ServerRequest(command)) = adapter.next_event().await.unwrap() else {
        panic!("expected command approval request");
    };
    let duplicate = command.clone();
    let mut tampered = command.clone();
    tampered.params["command"] = json!("different command");
    assert!(matches!(
        adapter
            .answer_server_request(tampered, RequestDecision::Accept)
            .await,
        Err(AdapterError::Malformed(_))
    ));
    adapter
        .answer_server_request(command, RequestDecision::Accept)
        .await
        .unwrap();
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected recorded response");
    };
    assert_eq!(
        raw.pointer("/response/result/decision")
            .and_then(|v| v.as_str()),
        Some("decline")
    );
    assert!(
        adapter
            .answer_server_request(duplicate, RequestDecision::Accept)
            .await
            .is_err()
    );

    let Some(RuntimeEvent::ServerRequest(input)) = adapter.next_event().await.unwrap() else {
        panic!("expected user input request");
    };
    adapter
        .answer_server_request(
            input,
            RequestDecision::UserInput(UserInputResponse {
                answers: [(
                    "q1".into(),
                    UserInputAnswer {
                        answers: vec!["A".into()],
                    },
                )]
                .into(),
            }),
        )
        .await
        .unwrap();
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected cancellation response");
    };
    assert_eq!(
        raw.pointer("/response/error/code").and_then(|v| v.as_i64()),
        Some(-32800)
    );

    assert!(adapter.input_blocked());

    let Some(RuntimeEvent::ServerRequest(mismatch)) = adapter.next_event().await.unwrap() else {
        panic!("expected identity mismatch request");
    };
    assert!(matches!(
        adapter
            .answer_server_request(mismatch, RequestDecision::Accept)
            .await,
        Err(AdapterError::IdentityMismatch { .. })
    ));
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected mismatch rejection");
    };
    assert_eq!(
        raw.pointer("/response/error/code").and_then(|v| v.as_i64()),
        Some(-32600)
    );

    let Some(RuntimeEvent::ServerRequest(unknown)) = adapter.next_event().await.unwrap() else {
        panic!("expected unknown request");
    };
    adapter
        .answer_server_request(unknown, RequestDecision::Accept)
        .await
        .unwrap();
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected unknown request rejection");
    };
    assert_eq!(
        raw.pointer("/response/error/code").and_then(|v| v.as_i64()),
        Some(-32601)
    );
    adapter.shutdown().await;
}

#[tokio::test]
async fn interactive_explicit_approval_is_the_only_path_that_accepts() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-requests"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    adapter.start_turn("prompt", None, None).await.unwrap();
    let Some(RuntimeEvent::ServerRequest(request)) = adapter.next_event().await.unwrap() else {
        panic!("expected approval request")
    };
    adapter
        .answer_server_request(request, RequestDecision::Accept)
        .await
        .unwrap();
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected response observation")
    };
    assert_eq!(
        raw.pointer("/response/result/decision")
            .and_then(|v| v.as_str()),
        Some("accept")
    );
    let Some(RuntimeEvent::ServerRequest(input)) = adapter.next_event().await.unwrap() else {
        panic!("expected user input request")
    };
    adapter
        .answer_server_request(
            input,
            RequestDecision::UserInput(UserInputResponse {
                answers: [(
                    "q1".into(),
                    UserInputAnswer {
                        answers: vec!["A".into()],
                    },
                )]
                .into(),
            }),
        )
        .await
        .unwrap();
    let Some(RuntimeEvent::UnknownAdditive { raw, .. }) = adapter.next_event().await.unwrap()
    else {
        panic!("expected answer observation")
    };
    assert_eq!(
        raw.pointer("/response/result/answers/q1/answers/0")
            .and_then(|v| v.as_str()),
        Some("A")
    );
    drop(adapter);
}

#[tokio::test]
async fn known_informational_events_do_not_poison_a_completed_turn() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-normal-events"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    adapter.start_turn("prompt", None, None).await.unwrap();
    let mut observed = 0;
    let mut rate_metadata = false;
    loop {
        match adapter.next_event().await.unwrap().unwrap() {
            RuntimeEvent::Metadata { method, .. } if method == "account/rateLimits/updated" => {
                observed += 1;
                rate_metadata = true;
            }
            RuntimeEvent::Metadata { .. } => observed += 1,
            RuntimeEvent::Usage { .. } => {}
            RuntimeEvent::Completed(result) => {
                assert_eq!(result.status, TurnStatus::Completed);
                break;
            }
            RuntimeEvent::UnknownCritical { method, .. } => panic!("unexpected critical: {method}"),
            _ => {}
        }
    }
    assert_eq!(observed, 10);
    assert!(rate_metadata);
    adapter.start_turn("next", None, None).await.unwrap();
    adapter.shutdown().await;
}

#[tokio::test]
async fn active_resumed_thread_cannot_start_another_turn() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-resume-active"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    assert!(matches!(
        adapter.resume_thread(ThreadId("thr_fixture".into())).await,
        Err(AdapterError::UnknownOutcome(_))
    ));
    assert!(matches!(
        adapter.start_turn("must not start", None, None).await,
        Err(AdapterError::UnknownOutcome(_))
    ));
    adapter.shutdown().await;
}

#[tokio::test]
async fn dropping_a_sent_start_future_does_not_unlock_the_adapter() {
    let workspace = std::env::temp_dir().join(format!(
        "orchestrator-cancel-start-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&workspace).unwrap();
    let mut policy = policy(ApprovalMode::Interactive, false);
    policy.cwd = workspace.clone();
    let mut adapter = CodexAdapter::connect(config("adapter-cancel-start"), policy)
        .await
        .unwrap();
    adapter.start_thread().await.unwrap();
    let received = workspace.join("turn-received");
    {
        let start = adapter.start_turn("first", None, None);
        tokio::pin!(start);
        tokio::select! {
            result = &mut start => panic!("unexpected start result: {result:?}"),
            result = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                while !received.exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            }) => result.unwrap(),
        }
    }
    assert!(matches!(
        adapter.start_turn("must not repeat", None, None).await,
        Err(AdapterError::UnknownOutcome(_))
    ));
    adapter.shutdown().await;
    std::fs::remove_dir_all(workspace).unwrap();
}

#[tokio::test]
async fn effective_settings_change_must_preserve_policy() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-settings-conflict"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter.start_thread().await.unwrap();
    adapter.start_turn("prompt", None, None).await.unwrap();
    let result = loop {
        match adapter.next_event().await {
            Ok(Some(RuntimeEvent::Completed(_))) => panic!("policy mismatch was ignored"),
            Ok(Some(_)) => {}
            other => break other,
        }
    };
    assert!(matches!(result, Err(AdapterError::PolicyConflict(_))));
    assert!(
        adapter
            .start_turn("must not start", None, None)
            .await
            .is_err()
    );
    adapter.shutdown().await;
}

#[tokio::test]
async fn resumed_turn_ignores_only_known_historical_notifications() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-resume-history"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    let thread = ThreadId("thr_fixture".into());
    adapter.resume_thread(thread.clone()).await.unwrap();
    let active = adapter.start_turn("next", None, None).await.unwrap();
    for expected in ["thread/tokenUsage/updated", "turn/completed"] {
        let event = adapter.next_event().await.unwrap().unwrap();
        let RuntimeEvent::Historical {
            method,
            thread_id,
            turn_id,
        } = event
        else {
            panic!("expected historical notification");
        };
        assert_eq!(method, expected);
        assert_eq!(thread_id, thread);
        assert_eq!(turn_id.0, "turn_old");
    }
    let mut usage_events = 0;
    let mut goal_cleared = false;
    loop {
        match adapter.next_event().await.unwrap().unwrap() {
            RuntimeEvent::Metadata { method, .. } if method == "thread/goal/cleared" => {
                goal_cleared = true;
            }
            RuntimeEvent::UnknownCritical { method, .. } => panic!("unexpected critical: {method}"),
            RuntimeEvent::Usage { turn_id, .. } => {
                assert_eq!(turn_id, active);
                usage_events += 1;
            }
            RuntimeEvent::Completed(result) => {
                assert_eq!(result.id, active);
                assert_eq!(result.status, TurnStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(usage_events, 2);
    assert!(goal_cleared);
    adapter.shutdown().await;
}

#[tokio::test]
async fn resumed_turn_does_not_ignore_unknown_turn_identity() {
    let mut adapter = CodexAdapter::connect(
        config("adapter-resume-foreign"),
        policy(ApprovalMode::Interactive, false),
    )
    .await
    .unwrap();
    adapter
        .resume_thread(ThreadId("thr_fixture".into()))
        .await
        .unwrap();
    let active = adapter.start_turn("next", None, None).await.unwrap();
    assert!(matches!(
        adapter.next_event().await,
        Err(AdapterError::IdentityMismatch { expected, actual })
            if expected == active.0 && actual == "turn_unknown"
    ));
    assert!(
        adapter
            .start_turn("must not overlap", None, None)
            .await
            .is_err()
    );
    adapter.shutdown().await;
}
