use codex_orchestrator::{
    TransportConfig,
    controls::{self, Compatibility},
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
async fn discovers_models_and_keeps_unknown_limits_unknown() {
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
    assert!(capabilities.account.is_none());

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
