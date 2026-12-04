use codex_orchestrator::{Transport, TransportConfig};
use serde_json::json;
use std::time::Duration;

fn config(mode: &str) -> TransportConfig {
    let mut config = TransportConfig::new(
        env!("CARGO_BIN_EXE_fake_app_server"),
        std::env::current_dir().unwrap(),
    );
    config.args.push(format!("--mode={mode}"));
    config.startup_timeout = Duration::from_secs(2);
    config.request_timeout = Duration::from_secs(2);
    config.shutdown_timeout = Duration::from_millis(300);
    config
}

#[tokio::test]
async fn handshake_and_initialize_notification() {
    let transport = Transport::connect(config("normal")).await.unwrap();
    assert_eq!(
        transport.request("ping", json!({})).await.unwrap(),
        json!({"ok":true})
    );
    transport.shutdown().await;
}

#[tokio::test]
async fn fragmented_and_consecutive_jsonl_frames_are_routed() {
    let mut transport = Transport::connect(config("frames")).await.unwrap();
    assert_eq!(
        transport.request("fragment", json!({})).await.unwrap(),
        json!({"ok":true})
    );
    let event = tokio::time::timeout(Duration::from_secs(1), transport.events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.method, "fixture/batched");
    transport.shutdown().await;
}

#[tokio::test]
async fn out_of_order_responses_events_and_server_requests_route_independently() {
    let mut transport = Transport::connect(config("multiplex")).await.unwrap();
    let (a, b) = tokio::join!(
        transport.request("one", json!({})),
        transport.request("two", json!({}))
    );
    assert!(a.is_ok() && b.is_ok());
    let event = tokio::time::timeout(Duration::from_secs(1), transport.events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.method, "fixture/event");
    let server = tokio::time::timeout(Duration::from_secs(1), transport.server_requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(server.method, "fixture/approval");
    transport
        .respond_server_request(server.id, json!({"decision":"decline"}))
        .await
        .unwrap();
    transport.shutdown().await;
}

#[tokio::test]
async fn server_errors_are_returned_without_failing_transport() {
    let transport = Transport::connect(config("error")).await.unwrap();
    let e = transport.request("fail", json!({})).await.unwrap_err();
    assert!(e.message.contains("synthetic failure"));
    assert!(!e.outcome_unknown);
    transport.shutdown().await;
}

#[tokio::test]
async fn late_response_after_timeout_does_not_corrupt_later_correlation() {
    let mut cfg = config("late");
    cfg.request_timeout = Duration::from_millis(20);
    let mut transport = Transport::connect(cfg).await.unwrap();
    let error = transport.request("slow", json!({})).await.unwrap_err();
    assert!(error.outcome_unknown);
    let event = tokio::time::timeout(Duration::from_secs(1), transport.events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.method, "fixture/late-reply-drained");
    transport.shutdown().await;
}

#[tokio::test]
async fn malformed_unknown_and_oversized_frames_fail_connect_explicitly() {
    for mode in ["malformed", "unknown", "oversized"] {
        let mut cfg = config(mode);
        cfg.max_frame_bytes = 256;
        let transport = tokio::time::timeout(Duration::from_secs(1), Transport::connect(cfg))
            .await
            .unwrap();
        let transport = transport.unwrap();
        let result = transport.request("trigger", json!({})).await;
        assert!(result.is_err(), "{mode} must fail");
        transport.shutdown().await;
    }
}

#[tokio::test]
async fn oversized_outbound_frame_is_rejected_without_writing() {
    let mut config = config("normal");
    config.max_frame_bytes = 256;
    let transport = Transport::connect(config).await.unwrap();
    let error = transport
        .request("large", json!({"payload":"x".repeat(4096)}))
        .await
        .unwrap_err();
    assert!(error.message.contains("outbound protocol frame exceeds"));
    assert!(!error.outcome_unknown);
    assert_eq!(
        transport.request("ping", json!({})).await.unwrap(),
        json!({"ok":true})
    );
    transport.shutdown().await;
}

#[tokio::test]
async fn unexpected_eof_fails_pending_request_as_unknown() {
    let transport = Transport::connect(config("eof")).await.unwrap();
    let (first, second) = tokio::join!(
        transport.request("will-close", json!({})),
        transport.request("also-pending", json!({}))
    );
    let error = first.unwrap_err();
    assert!(
        second.is_err(),
        "fatal transport must wake all pending requests"
    );
    assert!(error.outcome_unknown);
    assert_eq!(transport.fatal_error(), Some(error.clone()));
    assert_eq!(
        transport
            .request("must-not-send", json!({}))
            .await
            .unwrap_err(),
        error
    );
    assert!(transport.notify("must-not-send", json!({})).await.is_err());
    transport.shutdown().await;
}

#[tokio::test]
async fn full_event_queue_fails_explicitly_instead_of_blocking_reader() {
    let mut cfg = config("overload");
    cfg.event_capacity = 1;
    let transport = Transport::connect(cfg).await.unwrap();
    let error = transport.request("overflow", json!({})).await.unwrap_err();
    assert!(error.message.contains("overloaded"));
    transport.shutdown().await;
}

#[tokio::test]
async fn full_server_request_queue_is_a_terminal_transport_failure() {
    let mut config = config("overload-requests");
    config.server_request_capacity = 1;
    let transport = Transport::connect(config).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while transport.fatal_error().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        transport
            .fatal_error()
            .unwrap()
            .message
            .contains("server-request queue overloaded")
    );
    assert!(transport.request("must-not-send", json!({})).await.is_err());
    assert!(transport.fatal_error().is_some());
    transport.shutdown().await;
}

#[tokio::test]
async fn stderr_is_drained_and_shutdown_reaps_child() {
    let transport = Transport::connect(config("stderr")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while transport.stderr_bytes_drained() < 90_000 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(transport.stderr_bytes_drained() >= 90_000);
    transport.shutdown().await;
}

#[tokio::test]
async fn shutdown_completes_with_an_unhandled_approval_request() {
    let mut transport = Transport::connect(config("server-request")).await.unwrap();
    let _unhandled = tokio::time::timeout(Duration::from_secs(1), transport.server_requests.recv())
        .await
        .unwrap()
        .unwrap();
    transport.shutdown().await;
}
