use codex_orchestrator::{
    TransportConfig,
    controls::{self, Compatibility, RequestDecision, RuntimeControls},
};
use std::{path::PathBuf, time::Duration};

fn config(mode: &str) -> TransportConfig {
    let mut config = TransportConfig::new(
        env!("CARGO_BIN_EXE_fake_app_server"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    );
    config.args.push(format!("--mode={mode}"));
    config.request_timeout = Duration::from_secs(2);
    config
}

#[tokio::test]
async fn discovers_models_and_reasoning_efforts_across_pages_and_keeps_unknown_limits_unknown() {
    let (compatibility, capabilities) =
        controls::check_compatibility(config("capabilities"), "9.9.9".into())
            .await
            .unwrap();
    assert!(matches!(
        compatibility,
        Compatibility::UnknownVersionWarning { .. }
    ));
    assert_eq!(capabilities.models.len(), 2);
    assert_eq!(capabilities.models[0].id, "model-a");
    assert_eq!(
        capabilities.models[0]
            .supported_reasoning_efforts
            .as_ref()
            .unwrap()[0]["reasoningEffort"],
        "medium"
    );
    assert!(capabilities.rate_limits.is_none());
    assert!(
        capabilities
            .rate_limit_reason
            .as_deref()
            .unwrap()
            .contains("unsupported")
    );
    assert!(capabilities.account.is_none());

    let mut client = RuntimeControls::connect(config("capabilities"))
        .await
        .unwrap();
    let update = client.next_event(Duration::from_secs(1)).await.unwrap();
    assert_eq!(update.method, "account/rateLimits/updated");
    assert_eq!(update.params["rateLimits"], serde_json::Value::Null);
    client.shutdown().await;

    let (known, _) = controls::check_compatibility(config("capabilities"), "0.173.0".into())
        .await
        .unwrap();
    assert!(matches!(known, Compatibility::Compatible { .. }));
}

#[tokio::test]
async fn refuses_a_required_model_list_incompatibility() {
    let result = controls::check_compatibility(config("incompatible"), "0.173.0".into()).await;
    assert!(matches!(result, Err(controls::ControlError::Transport(_))));
}

#[tokio::test]
async fn explicit_approval_cancellation_user_input_and_unknown_requests_are_correlated() {
    let mut controls = RuntimeControls::connect(config("requests")).await.unwrap();
    let command = controls.next_request(Duration::from_secs(1)).await.unwrap();
    assert_eq!(command.method, "item/commandExecution/requestApproval");
    assert_eq!(command.params["command"], "echo safe");
    assert!(
        !controls
            .handle_interactive(command, Duration::from_secs(1), async {
                Some(RequestDecision::Accept)
            })
            .await
            .unwrap()
    );
    let response = controls.next_event(Duration::from_secs(1)).await.unwrap();
    assert_eq!(
        response
            .params
            .pointer("/response/result/decision")
            .and_then(|v| v.as_str()),
        Some("accept")
    );

    let file = controls.next_request(Duration::from_secs(1)).await.unwrap();
    controls
        .answer(file, RequestDecision::Cancel)
        .await
        .unwrap();
    let response = controls.next_event(Duration::from_secs(1)).await.unwrap();
    assert_eq!(
        response
            .params
            .pointer("/response/result/decision")
            .and_then(|v| v.as_str()),
        Some("cancel")
    );
    let input = controls.next_request(Duration::from_secs(1)).await.unwrap();
    controls
        .answer(
            input,
            RequestDecision::UserInput(controls::UserInputResponse {
                answers: [(
                    "q1".to_owned(),
                    controls::UserInputAnswer {
                        answers: vec!["A".to_owned()],
                    },
                )]
                .into(),
            }),
        )
        .await
        .unwrap();
    let response = controls.next_event(Duration::from_secs(1)).await.unwrap();
    assert_eq!(
        response
            .params
            .pointer("/response/result/answers/q1/answers/0")
            .and_then(|v| v.as_str()),
        Some("A")
    );
    let unknown = controls.next_request(Duration::from_secs(1)).await.unwrap();
    assert_eq!(unknown.method, "fixture/unknownRequest");
    controls
        .answer(unknown, RequestDecision::Accept)
        .await
        .unwrap();
    let response = controls.next_event(Duration::from_secs(1)).await.unwrap();
    assert_eq!(
        response
            .params
            .pointer("/response/error/code")
            .and_then(|v| v.as_i64()),
        Some(-32601)
    );
    controls.shutdown().await;
}

#[tokio::test]
async fn unattended_denies_without_claiming_approval_denial_blocks_progress_and_reports_required_input()
 {
    let mut controls = RuntimeControls::connect(config("requests")).await.unwrap();
    let command = controls.next_request(Duration::from_secs(1)).await.unwrap();
    assert!(!controls.deny_unattended(command).await.unwrap());
    let file = controls.next_request(Duration::from_secs(1)).await.unwrap();
    assert!(!controls.deny_unattended(file).await.unwrap());
    let input = controls.next_request(Duration::from_secs(1)).await.unwrap();
    assert!(controls.deny_unattended(input).await.unwrap());
    controls.shutdown().await;
}

#[tokio::test]
async fn missing_interactive_handler_times_out_to_cancel() {
    let mut controls = RuntimeControls::connect(config("requests")).await.unwrap();
    let request = controls.next_request(Duration::from_secs(1)).await.unwrap();
    let timed_out = controls
        .handle_interactive(request, Duration::from_millis(5), std::future::pending())
        .await
        .unwrap();
    assert!(timed_out);
    controls.shutdown().await;
}
