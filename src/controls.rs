//! Version-aware diagnostics and explicit Codex App Server runtime controls.

use crate::{Transport, TransportConfig, TransportError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Command, time::Duration};

pub const AUDITED_CLI_VERSION: &str = "0.173.0";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub model: String,
    pub display_name: String,
    /// `None` represents an absent or malformed catalog field; an empty list is explicit.
    pub supported_reasoning_efforts: Option<Vec<Value>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Capabilities {
    pub models: Vec<ModelInfo>,
    /// `None` means the method was unavailable or returned an unknown shape.
    pub rate_limits: Option<Value>,
    pub rate_limit_reason: Option<String>,
    pub account: Option<Value>,
    pub account_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Compatibility {
    Compatible { cli_version: String },
    UnknownVersionWarning { cli_version: String, note: String },
}

#[derive(Debug)]
pub enum ControlError {
    Transport(TransportError),
    Incompatible(String),
    Invalid(String),
}
impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ControlError {}
impl From<TransportError> for ControlError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

/// A separate short-lived client is used for model discovery and compatibility probes.
pub struct RuntimeControls {
    transport: Transport,
}

impl RuntimeControls {
    pub async fn connect(config: TransportConfig) -> Result<Self, ControlError> {
        Ok(Self {
            transport: Transport::connect(config).await?,
        })
    }

    /// Probe only initialize and stable capability reads. This never starts a thread or turn.
    pub async fn inspect(&self) -> Result<Capabilities, ControlError> {
        let models = self.all_models().await?;
        let (rate_limits, rate_limit_reason) = match self
            .transport
            .request("account/rateLimits/read", json!({}))
            .await
        {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let (account, account_reason) =
            match self.transport.request("account/read", json!({})).await {
                Ok(value) => (Some(value), None),
                Err(error) => (None, Some(error.to_string())),
            };
        Ok(Capabilities {
            models,
            rate_limits,
            rate_limit_reason,
            account,
            account_reason,
        })
    }

    async fn all_models(&self) -> Result<Vec<ModelInfo>, ControlError> {
        let mut cursor: Option<String> = None;
        let mut models = Vec::new();
        for _ in 0..100 {
            let result = self
                .transport
                .request("model/list", json!({"cursor":cursor,"includeHidden":false}))
                .await?;
            let data = result
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    ControlError::Incompatible(
                        "model/list response omitted required data array".into(),
                    )
                })?;
            for item in data {
                let id = item.get("id").and_then(Value::as_str).ok_or_else(|| {
                    ControlError::Incompatible("model/list item omitted id".into())
                })?;
                let model = item.get("model").and_then(Value::as_str).unwrap_or(id);
                let display_name = item
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(model);
                let supported_reasoning_efforts = item
                    .get("supportedReasoningEfforts")
                    .and_then(Value::as_array)
                    .cloned();
                models.push(ModelInfo {
                    id: id.into(),
                    model: model.into(),
                    display_name: display_name.into(),
                    supported_reasoning_efforts,
                });
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                return Ok(models);
            }
        }
        Err(ControlError::Incompatible(
            "model/list pagination exceeded 100 pages".into(),
        ))
    }

    pub async fn next_event(&mut self, wait: Duration) -> Option<crate::Event> {
        tokio::time::timeout(wait, self.transport.events.recv())
            .await
            .ok()
            .flatten()
    }

    pub async fn shutdown(self) {
        self.transport.shutdown().await;
    }
}

pub fn installed_version(executable: &str) -> Result<String, ControlError> {
    let output = Command::new(executable)
        .arg("--version")
        .output()
        .map_err(|e| ControlError::Invalid(format!("run {executable} --version: {e}")))?;
    if !output.status.success() {
        return Err(ControlError::Invalid(format!(
            "{executable} --version exited with {}",
            output.status
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let version = text.split_whitespace().last().unwrap_or_default().trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    if version.is_empty() {
        return Err(ControlError::Invalid("CLI version output was empty".into()));
    }
    Ok(version.to_owned())
}

/// Version equality is only the initial audited schema reference; every version still gets a real non-model probe.
pub async fn check_compatibility(
    config: TransportConfig,
    version: String,
) -> Result<(Compatibility, Capabilities), ControlError> {
    let client = RuntimeControls::connect(config).await?;
    let capabilities = client.inspect().await?;
    client.shutdown().await;
    if version == AUDITED_CLI_VERSION {
        Ok((
            Compatibility::Compatible {
                cli_version: version,
            },
            capabilities,
        ))
    } else {
        Ok((Compatibility::UnknownVersionWarning { cli_version:version, note:"version is not the audited schema reference; non-model handshake and required model/list probe succeeded; handshake does not prove runtime or sandbox compatibility".into() }, capabilities))
    }
}

pub fn default_config(executable: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> TransportConfig {
    let mut config = TransportConfig::new(executable, cwd);
    config.request_timeout = Duration::from_secs(8);
    config.startup_timeout = Duration::from_secs(8);
    config
}
