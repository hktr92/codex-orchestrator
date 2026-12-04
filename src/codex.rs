//! Typed session and turn adapter for the audited Codex App Server v2 wire contract.
//!
//! Token usage is returned as provider snapshots (`last` for one turn and `total`
//! cumulative for the thread). Consumers must replace cumulative snapshots rather
//! than add notifications. Missing fields remain `None`; resume may repeat totals.
//! No subscription quota can be inferred from these token counts.

use crate::{Event as WireEvent, Transport, TransportError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TurnId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalMode {
    Interactive,
    Unattended,
}

/// Explicit minimum runtime policy. Network is disabled unless opted in by the project.
#[derive(Clone, Debug)]
pub struct RuntimePolicy {
    pub mode: ApprovalMode,
    pub network_access: bool,
    pub cwd: PathBuf,
    pub model: String,
}

impl RuntimePolicy {
    fn approval(&self) -> &'static str {
        match self.mode {
            ApprovalMode::Interactive => "on-request",
            ApprovalMode::Unattended => "never",
        }
    }
    fn sandbox_policy(&self) -> Value {
        json!({"type":"workspaceWrite", "networkAccess":self.network_access, "writableRoots":[self.cwd]})
    }
    fn verify(&self, value: &Value) -> Result<(), AdapterError> {
        let approval = value.get("approvalPolicy").and_then(Value::as_str);
        if approval != Some(self.approval()) {
            return Err(AdapterError::PolicyConflict(format!(
                "effective approval policy {:?} conflicts with required {}",
                approval,
                self.approval()
            )));
        }
        let sandbox = value.get("sandbox").unwrap_or(&Value::Null);
        let kind = sandbox.get("type").and_then(Value::as_str);
        let network = sandbox.get("networkAccess").and_then(Value::as_bool);
        if kind != Some("workspaceWrite") || network != Some(self.network_access) {
            return Err(AdapterError::PolicyConflict("effective sandbox/network policy is missing or conflicts with workspace-write policy".into()));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum AdapterError {
    Transport(TransportError),
    Malformed(String),
    IdentityMismatch { expected: String, actual: String },
    PolicyConflict(String),
    UnknownOutcome(String),
}
impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for AdapterError {}
impl From<TransportError> for AdapterError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnStatus {
    Completed,
    Failed,
    Interrupted,
    InProgress,
    Unknown(String),
}

#[derive(Clone, Debug)]
pub struct TurnResult {
    pub id: TurnId,
    pub status: TurnStatus,
    pub raw: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdown {
    pub input_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct TokenUsage {
    pub last: Option<UsageBreakdown>,
    pub total: Option<UsageBreakdown>,
}

#[derive(Clone, Debug)]
pub enum RuntimeEvent {
    Message {
        thread_id: ThreadId,
        turn_id: Option<TurnId>,
        raw: Value,
    },
    CommandProgress {
        thread_id: ThreadId,
        turn_id: Option<TurnId>,
        raw: Value,
    },
    Error {
        thread_id: Option<ThreadId>,
        turn_id: Option<TurnId>,
        raw: Value,
    },
    Metadata {
        method: String,
        thread_id: Option<ThreadId>,
        turn_id: Option<TurnId>,
        raw: Value,
    },
    Usage {
        thread_id: ThreadId,
        turn_id: TurnId,
        usage: TokenUsage,
    },
    Completed(TurnResult),
    UnknownAdditive {
        method: String,
        raw: Value,
    },
    UnknownCritical {
        method: String,
        raw: Value,
    },
}

pub struct CodexAdapter {
    transport: Transport,
    policy: RuntimePolicy,
    thread: Option<ThreadId>,
    active_turn: Option<TurnId>,
}

impl CodexAdapter {
    pub async fn connect(
        mut config: crate::TransportConfig,
        policy: RuntimePolicy,
    ) -> Result<Self, AdapterError> {
        config.cwd = policy.cwd.clone();
        config.startup_timeout = config.startup_timeout.min(Duration::from_secs(30));
        let transport = Transport::connect(config).await?;
        Ok(Self {
            transport,
            policy,
            thread: None,
            active_turn: None,
        })
    }

    pub fn thread_id(&self) -> Option<&ThreadId> {
        self.thread.as_ref()
    }

    pub async fn start_thread(&mut self) -> Result<ThreadId, AdapterError> {
        if self.thread.is_some() {
            return Err(AdapterError::Malformed(
                "adapter already owns a thread".into(),
            ));
        }
        let params = json!({
            "cwd": self.policy.cwd,
            "model": self.policy.model,
            "sandbox":"workspace-write",
            "approvalPolicy":self.policy.approval(),
            "config":{"sandbox_workspace_write":{"network_access":self.policy.network_access}}
        });
        let result = self.transport.request("thread/start", params).await?;
        self.policy.verify(&result)?;
        let id = string_at(&result, &["thread", "id"])?;
        let id = ThreadId(id);
        self.thread = Some(id.clone());
        Ok(id)
    }

    pub async fn resume_thread(&mut self, thread_id: ThreadId) -> Result<(), AdapterError> {
        let result = self.transport.request("thread/resume", json!({
            "threadId":thread_id.0, "cwd":self.policy.cwd, "model":self.policy.model,
            "sandbox":"workspace-write", "approvalPolicy":self.policy.approval(),
            "config":{"sandbox_workspace_write":{"network_access":self.policy.network_access}}
        })).await?;
        self.policy.verify(&result)?;
        let actual = string_at(&result, &["thread", "id"])?;
        if actual != thread_id.0 {
            return Err(AdapterError::IdentityMismatch {
                expected: thread_id.0,
                actual,
            });
        }
        self.thread = Some(thread_id);
        Ok(())
    }

    pub async fn read_thread(&self, thread_id: &ThreadId) -> Result<Value, AdapterError> {
        let result = self
            .transport
            .request(
                "thread/read",
                json!({"threadId":thread_id.0,"includeTurns":true}),
            )
            .await?;
        let actual = string_at(&result, &["thread", "id"])?;
        if actual != thread_id.0 {
            return Err(AdapterError::IdentityMismatch {
                expected: thread_id.0.clone(),
                actual,
            });
        }
        Ok(result)
    }

    pub async fn start_turn(
        &mut self,
        prompt: &str,
        effort: Option<&str>,
        output_schema: Option<Value>,
    ) -> Result<TurnId, AdapterError> {
        let thread_id = self.thread.as_ref().ok_or_else(|| {
            AdapterError::Malformed("thread identity required before turn/start".into())
        })?;
        if self.active_turn.is_some() {
            return Err(AdapterError::Malformed("active turn already exists".into()));
        }
        let mut params = json!({
            "threadId":thread_id.0, "input":[{"type":"text","text":prompt}], "cwd":self.policy.cwd,
            "model":self.policy.model, "effort":effort, "approvalPolicy":self.policy.approval(),
            "sandboxPolicy":self.policy.sandbox_policy()
        });
        if let Some(schema) = output_schema {
            params["outputSchema"] = schema;
        }
        let result = match self.transport.request("turn/start", params).await {
            Ok(value) => value,
            Err(error) if error.outcome_unknown => {
                return Err(AdapterError::UnknownOutcome(format!(
                    "turn/start outcome unknown; thread {} retained; do not retry automatically: {error}",
                    thread_id.0
                )));
            }
            Err(error) => return Err(error.into()),
        };
        let turn = result
            .get("turn")
            .ok_or_else(|| AdapterError::Malformed("turn/start response omitted turn".into()))?;
        let id = TurnId(
            turn.get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    AdapterError::Malformed("turn/start response omitted turn id".into())
                })?
                .to_owned(),
        );
        self.active_turn = Some(id.clone());
        Ok(id)
    }

    /// Maps one queued provider notification. Event queue overload is an explicit transport error.
    pub async fn next_event(&mut self) -> Result<Option<RuntimeEvent>, AdapterError> {
        let Some(event) = self.transport.events.recv().await else {
            return Ok(None);
        };
        self.map_event(event).map(Some)
    }

    fn map_event(&mut self, event: WireEvent) -> Result<RuntimeEvent, AdapterError> {
        let p = &event.params;
        let thread = p
            .get("threadId")
            .and_then(Value::as_str)
            .map(|s| ThreadId(s.to_owned()));
        let turn = p
            .get("turnId")
            .and_then(Value::as_str)
            .or_else(|| p.pointer("/turn/id").and_then(Value::as_str))
            .map(|s| TurnId(s.to_owned()));
        if let (Some(expected), Some(actual)) = (&self.thread, &thread)
            && expected != actual
        {
            return Err(AdapterError::IdentityMismatch {
                expected: expected.0.clone(),
                actual: actual.0.clone(),
            });
        }
        if let (Some(expected), Some(actual)) = (&self.active_turn, &turn)
            && expected != actual
        {
            return Err(AdapterError::IdentityMismatch {
                expected: expected.0.clone(),
                actual: actual.0.clone(),
            });
        }
        match event.method.as_str() {
            "thread/tokenUsage/updated" => {
                let thread = thread
                    .ok_or_else(|| AdapterError::Malformed("usage missing threadId".into()))?;
                let turn =
                    turn.ok_or_else(|| AdapterError::Malformed("usage missing turnId".into()))?;
                let usage =
                    serde_json::from_value(p.get("tokenUsage").cloned().unwrap_or(Value::Null))
                        .map_err(|e| AdapterError::Malformed(format!("invalid usage: {e}")))?;
                Ok(RuntimeEvent::Usage {
                    thread_id: thread,
                    turn_id: turn,
                    usage,
                })
            }
            "turn/completed" => {
                let turn_value = p
                    .get("turn")
                    .ok_or_else(|| AdapterError::Malformed("turn/completed missing turn".into()))?;
                let id = turn_value
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| AdapterError::Malformed("turn/completed missing id".into()))?
                    .to_owned();
                let status = match turn_value
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                {
                    "completed" => TurnStatus::Completed,
                    "failed" => TurnStatus::Failed,
                    "interrupted" => TurnStatus::Interrupted,
                    "inProgress" => TurnStatus::InProgress,
                    other => TurnStatus::Unknown(other.to_owned()),
                };
                self.active_turn = None;
                Ok(RuntimeEvent::Completed(TurnResult {
                    id: TurnId(id),
                    status,
                    raw: turn_value.clone(),
                }))
            }
            "item/agentMessage/delta" | "item/agentMessage/updated" => Ok(RuntimeEvent::Message {
                thread_id: thread
                    .ok_or_else(|| AdapterError::Malformed("message missing threadId".into()))?,
                turn_id: turn,
                raw: p.clone(),
            }),
            "item/commandExecution/outputDelta" | "item/commandExecution/updated" => {
                Ok(RuntimeEvent::CommandProgress {
                    thread_id: thread.ok_or_else(|| {
                        AdapterError::Malformed("command event missing threadId".into())
                    })?,
                    turn_id: turn,
                    raw: p.clone(),
                })
            }
            "error" | "turn/error" => Ok(RuntimeEvent::Error {
                thread_id: thread,
                turn_id: turn,
                raw: p.clone(),
            }),
            method
                if method.starts_with("thread/")
                    || method.starts_with("turn/")
                    || method.starts_with("item/") =>
            {
                Ok(RuntimeEvent::UnknownCritical {
                    method: event.method,
                    raw: p.clone(),
                })
            }
            _ => Ok(RuntimeEvent::UnknownAdditive {
                method: event.method,
                raw: p.clone(),
            }),
        }
    }

    pub async fn shutdown(self) {
        self.transport.shutdown().await;
    }
}

fn string_at(value: &Value, path: &[&str]) -> Result<String, AdapterError> {
    let found = path
        .iter()
        .try_fold(value, |v, key| v.get(*key))
        .and_then(Value::as_str);
    found
        .map(str::to_owned)
        .ok_or_else(|| AdapterError::Malformed(format!("response missing {}", path.join("."))))
}
