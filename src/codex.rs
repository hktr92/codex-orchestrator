//! Typed session and turn adapter for the audited Codex App Server v2 wire contract.
//!
//! Token usage is returned as provider snapshots (`last` for one turn and `total`
//! cumulative for the thread). Consumers must replace cumulative snapshots rather
//! than add notifications. Missing fields remain `None`; resume may repeat totals.
//! No subscription quota can be inferred from these token counts.

use crate::preparation::PreparedWorkspace;
use crate::{Event as WireEvent, Transport, TransportError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadId(pub String);
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TurnId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalMode {
    Interactive,
    Unattended,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RequestDecision {
    Accept,
    Decline,
    Cancel,
    UserInput(UserInputResponse),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct UserInputResponse {
    pub answers: BTreeMap<String, UserInputAnswer>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct UserInputAnswer {
    pub answers: Vec<String>,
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
    fn thread_config(&self, workspace: Option<&PreparedWorkspace>) -> Value {
        match workspace {
            Some(ws) => json!({"sandbox_workspace_write":{
                 "network_access":self.network_access, "writable_roots":ws.writable_roots(),
                 "exclude_slash_tmp":true, "exclude_tmpdir_env_var":true
            }}),
            None => json!({"sandbox_workspace_write":{"network_access":self.network_access}}),
        }
    }
    fn sandbox_policy(&self, workspace: Option<&PreparedWorkspace>) -> Value {
        if let Some(ws) = workspace {
            return json!({"type":"workspaceWrite","networkAccess":self.network_access,
                "writableRoots":ws.writable_roots(),"excludeSlashTmp":true,"excludeTmpdirEnvVar":true});
        }
        json!({"type":"workspaceWrite", "networkAccess":self.network_access, "writableRoots":[self.cwd]})
    }
    fn verify(
        &self,
        value: &Value,
        workspace: Option<&PreparedWorkspace>,
    ) -> Result<(), AdapterError> {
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
        let expected = self.cwd.canonicalize().map_err(|error| {
            AdapterError::PolicyConflict(format!("cannot canonicalize requested cwd: {error}"))
        })?;
        let returned_cwd = value
            .get("cwd")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::PolicyConflict("effective cwd is missing".into()))?;
        let returned_cwd = PathBuf::from(returned_cwd)
            .canonicalize()
            .map_err(|error| {
                AdapterError::PolicyConflict(format!("cannot canonicalize effective cwd: {error}"))
            })?;
        if expected != returned_cwd {
            return Err(AdapterError::PolicyConflict(format!(
                "effective cwd {} differs from requested workspace {}",
                returned_cwd.display(),
                expected.display()
            )));
        }
        let roots = sandbox
            .get("writableRoots")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AdapterError::PolicyConflict(
                    "effective writableRoots is missing or malformed".into(),
                )
            })?;
        if let Some(ws) = workspace {
            if expected != ws.cwd()
                || sandbox["excludeSlashTmp"] != true
                || sandbox["excludeTmpdirEnvVar"] != true
            {
                return Err(AdapterError::PolicyConflict(
                    "scoped cwd or temporary directory exclusions changed".into(),
                ));
            }
            let mut required: HashSet<_> = ws.writable_roots().iter().collect();
            for entry in roots {
                let path =
                    PathBuf::from(entry.as_str().ok_or_else(|| {
                        AdapterError::PolicyConflict("invalid scoped root".into())
                    })?);
                if !required.remove(&path)
                    || !path.is_dir()
                    || path.canonicalize().ok().as_ref() != Some(&path)
                {
                    return Err(AdapterError::PolicyConflict(format!(
                        "unexpected or duplicate scoped root {}",
                        path.display()
                    )));
                }
            }
            if !required.is_empty() {
                return Err(AdapterError::PolicyConflict(
                    "missing scoped writable root".into(),
                ));
            }
            return Ok(());
        }
        let mut implicit = Vec::new();
        if sandbox.get("excludeSlashTmp").and_then(Value::as_bool) != Some(true) {
            implicit.push(PathBuf::from("/tmp"));
        }
        if sandbox.get("excludeTmpdirEnvVar").and_then(Value::as_bool) != Some(true)
            && let Some(tmpdir) = std::env::var_os("TMPDIR")
        {
            implicit.push(PathBuf::from(tmpdir));
        }
        let implicit: Vec<_> = implicit
            .into_iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        for root in roots {
            let root = root.as_str().ok_or_else(|| {
                AdapterError::PolicyConflict("effective writable root is not a path".into())
            })?;
            let root = PathBuf::from(root).canonicalize().map_err(|error| {
                AdapterError::PolicyConflict(format!(
                    "cannot canonicalize effective writable root: {error}"
                ))
            })?;
            if root != expected && !implicit.contains(&root) {
                return Err(AdapterError::PolicyConflict(format!(
                    "unexpected writable root {}",
                    root.display()
                )));
            }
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
pub struct ShutdownOutcome {
    /// True only when the server acknowledged the interrupt request.
    pub interrupt_request_accepted: bool,
    /// Set only after matching turn/completed; None means the terminal outcome is unknown.
    pub terminal_status: Option<TurnStatus>,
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
    /// A replay or delayed notification for a known terminal turn in the same thread.
    /// Never counts as active-turn usage or terminal evidence.
    Historical {
        method: String,
        thread_id: ThreadId,
        turn_id: TurnId,
    },
    ServerRequest(crate::ServerRequest),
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
    workspace: Option<PreparedWorkspace>,
    policy: RuntimePolicy,
    thread: Option<ThreadId>,
    active_turn: Option<TurnId>,
    terminal_turns: HashSet<TurnId>,
    uncertain: bool,
    unresolved_protocol: bool,
    answered_requests: HashSet<String>,
    pending_server_requests: HashMap<String, crate::ServerRequest>,
    input_blocked: bool,
    effective_policy: Option<Value>,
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
            workspace: None,
            policy,
            thread: None,
            active_turn: None,
            terminal_turns: HashSet::new(),
            uncertain: false,
            unresolved_protocol: false,
            answered_requests: HashSet::new(),
            pending_server_requests: HashMap::new(),
            input_blocked: false,
            effective_policy: None,
        })
    }

    /// Scoped transport seam. The host runner keeps multi-repository turns disabled
    /// until filesystem isolation and admission have been independently verified.
    pub async fn connect_prepared(
        config: crate::TransportConfig,
        mut policy: RuntimePolicy,
        workspace: PreparedWorkspace,
    ) -> Result<Self, AdapterError> {
        policy.cwd = workspace.cwd().to_owned();
        let mut adapter = Self::connect(config, policy).await?;
        adapter.workspace = Some(workspace);
        Ok(adapter)
    }

    pub fn thread_id(&self) -> Option<&ThreadId> {
        self.thread.as_ref()
    }

    /// Opaque server-returned approval and sandbox fields, retained after policy verification.
    pub fn effective_policy(&self) -> Option<&Value> {
        self.effective_policy.as_ref()
    }

    /// Required user input was cancelled during the current or most recent turn.
    pub fn input_blocked(&self) -> bool {
        self.input_blocked
    }

    pub(crate) fn outcome_uncertain(&self) -> bool {
        self.uncertain
    }

    pub async fn start_thread(&mut self) -> Result<ThreadId, AdapterError> {
        if self.thread.is_some() || self.uncertain {
            return Err(AdapterError::Malformed(
                "adapter already owns a thread".into(),
            ));
        }
        let params = json!({
            "cwd": self.policy.cwd,
            "model": self.policy.model,
            "sandbox":"workspace-write",
            "approvalPolicy":self.policy.approval(),
            "config":self.policy.thread_config(self.workspace.as_ref())
        });
        // Set the guard before awaiting: dropping this future must not unlock a possibly sent start.
        self.uncertain = true;
        let result = match self.transport.request("thread/start", params).await {
            Ok(result) => result,
            Err(error) if error.outcome_unknown => {
                self.uncertain = true;
                return Err(AdapterError::UnknownOutcome(format!(
                    "thread/start outcome unknown; do not retry on this adapter: {error}"
                )));
            }
            Err(error) => {
                self.uncertain = false;
                return Err(error.into());
            }
        };
        if let Err(error) = self.policy.verify(&result, self.workspace.as_ref()) {
            self.uncertain = true;
            return Err(error);
        }
        self.effective_policy = Some(json!({
            "approvalPolicy":result.get("approvalPolicy"),
            "sandbox":result.get("sandbox")
        }));
        let id = match string_at(&result, &["thread", "id"]) {
            Ok(id) => id,
            Err(error) => {
                self.uncertain = true;
                return Err(error);
            }
        };
        let id = ThreadId(id);
        self.thread = Some(id.clone());
        self.uncertain = false;
        Ok(id)
    }

    pub async fn resume_thread(&mut self, thread_id: ThreadId) -> Result<(), AdapterError> {
        if self.thread.is_some() || self.uncertain || self.active_turn.is_some() {
            return Err(AdapterError::Malformed(
                "adapter already owns a thread or uncertain session".into(),
            ));
        }
        self.uncertain = true;
        let result = match self
            .transport
            .request(
                "thread/resume",
                json!({
                    "threadId":thread_id.0, "cwd":self.policy.cwd, "model":self.policy.model,
                    "excludeTurns":false,
                    "sandbox":"workspace-write", "approvalPolicy":self.policy.approval(),
                    "config":self.policy.thread_config(self.workspace.as_ref())
                }),
            )
            .await
        {
            Ok(result) => result,
            Err(error) if error.outcome_unknown => {
                self.thread = Some(thread_id.clone());
                self.uncertain = true;
                return Err(AdapterError::UnknownOutcome(format!(
                    "thread/resume outcome unknown for {}: {error}",
                    thread_id.0
                )));
            }
            Err(error) => {
                self.uncertain = false;
                return Err(error.into());
            }
        };
        if let Err(error) = self.policy.verify(&result, self.workspace.as_ref()) {
            self.thread = Some(thread_id);
            self.uncertain = true;
            return Err(error);
        }
        self.effective_policy = Some(json!({
            "approvalPolicy":result.get("approvalPolicy"),
            "sandbox":result.get("sandbox")
        }));
        let actual = match string_at(&result, &["thread", "id"]) {
            Ok(actual) => actual,
            Err(error) => {
                self.thread = Some(thread_id.clone());
                self.uncertain = true;
                return Err(error);
            }
        };
        if actual != thread_id.0 {
            self.thread = Some(thread_id.clone());
            self.uncertain = true;
            return Err(AdapterError::IdentityMismatch {
                expected: thread_id.0,
                actual,
            });
        }
        self.thread = Some(thread_id);
        if result
            .pointer("/thread/status/type")
            .and_then(Value::as_str)
            != Some("idle")
            || result
                .pointer("/thread/turns")
                .and_then(Value::as_array)
                .is_some_and(|turns| {
                    turns.iter().any(|turn| {
                        turn.get("status").and_then(Value::as_str) == Some("inProgress")
                    })
                })
        {
            return Err(AdapterError::UnknownOutcome(
                "resumed thread is not confirmed idle; reconcile before starting another turn"
                    .into(),
            ));
        }
        let turns = result
            .pointer("/thread/turns")
            .and_then(Value::as_array)
            .ok_or_else(|| AdapterError::UnknownOutcome("resume omitted turn history".into()))?;
        for turn in turns {
            let id = string_at(turn, &["id"])?;
            if !matches!(
                turn.get("status").and_then(Value::as_str),
                Some("completed" | "failed" | "interrupted")
            ) {
                return Err(AdapterError::UnknownOutcome(
                    "resumed history contains a nonterminal or unknown turn".into(),
                ));
            }
            self.terminal_turns.insert(TurnId(id));
        }
        self.uncertain = false;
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
        if self.uncertain {
            return Err(AdapterError::UnknownOutcome(
                "adapter session outcome is uncertain; a new turn is prohibited".into(),
            ));
        }
        let thread_id = self.thread.as_ref().ok_or_else(|| {
            AdapterError::Malformed("thread identity required before turn/start".into())
        })?;
        if self.active_turn.is_some() {
            return Err(AdapterError::Malformed("active turn already exists".into()));
        }
        let mut params = json!({
            "threadId":thread_id.0, "input":[{"type":"text","text":prompt}], "cwd":self.policy.cwd,
            "model":self.policy.model, "effort":effort, "approvalPolicy":self.policy.approval(),
            "sandboxPolicy":self.policy.sandbox_policy(self.workspace.as_ref())
        });
        if let Some(schema) = output_schema {
            params["outputSchema"] = schema;
        }
        self.uncertain = true;
        let result = match self.transport.request("turn/start", params).await {
            Ok(value) => value,
            Err(error) if error.outcome_unknown => {
                self.uncertain = true;
                return Err(AdapterError::UnknownOutcome(format!(
                    "turn/start outcome unknown; thread {} retained; do not retry automatically: {error}",
                    thread_id.0
                )));
            }
            Err(error) => {
                self.uncertain = false;
                return Err(error.into());
            }
        };
        let turn = result.get("turn").ok_or_else(|| {
            self.uncertain = true;
            AdapterError::UnknownOutcome(
                "turn/start response omitted turn; outcome is uncertain".into(),
            )
        })?;
        if turn.get("status").and_then(Value::as_str) != Some("inProgress") {
            self.uncertain = true;
            return Err(AdapterError::UnknownOutcome(
                "turn/start response has missing or non-active status; remote outcome is uncertain"
                    .into(),
            ));
        }
        let id = TurnId(
            turn.get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    self.uncertain = true;
                    AdapterError::UnknownOutcome(
                        "turn/start response omitted turn id; outcome is uncertain".into(),
                    )
                })?
                .to_owned(),
        );
        if self.terminal_turns.contains(&id) {
            self.uncertain = true;
            return Err(AdapterError::UnknownOutcome(
                "turn/start returned an already terminal turn identity".into(),
            ));
        }
        self.active_turn = Some(id.clone());
        self.input_blocked = false;
        self.uncertain = false;
        Ok(id)
    }

    /// Steer only the currently active turn; the server also enforces expectedTurnId.
    pub async fn steer_active(&self, text: &str) -> Result<(), AdapterError> {
        let thread = self.thread.as_ref().ok_or_else(|| {
            AdapterError::Malformed("thread identity required before steering".into())
        })?;
        let turn = self
            .active_turn
            .as_ref()
            .ok_or_else(|| AdapterError::Malformed("no active turn to steer".into()))?;
        if text.trim().is_empty() {
            return Err(AdapterError::Malformed(
                "steering input must not be empty".into(),
            ));
        }
        self.transport
            .request(
                "turn/steer",
                json!({
                    "threadId":thread.0,"expectedTurnId":turn.0,
                    "input":[{"type":"text","text":text}]
                }),
            )
            .await?;
        Ok(())
    }

    /// The response confirms only that interruption was requested. turn/completed confirms its outcome.
    pub async fn interrupt_active(&self) -> Result<(), AdapterError> {
        let thread = self.thread.as_ref().ok_or_else(|| {
            AdapterError::Malformed("thread identity required before interrupt".into())
        })?;
        let turn = self
            .active_turn
            .as_ref()
            .ok_or_else(|| AdapterError::Malformed("no active turn to interrupt".into()))?;
        self.transport
            .request(
                "turn/interrupt",
                json!({"threadId":thread.0,"turnId":turn.0}),
            )
            .await?;
        Ok(())
    }

    /// Receive notifications and server requests without blocking response correlation.
    pub async fn next_event(&mut self) -> Result<Option<RuntimeEvent>, AdapterError> {
        tokio::select! {
            biased;
            event = self.transport.events.recv() => match event {
                Some(event) => self.map_event(event).map(Some),
                None => {
                    if let Ok(request) = self.transport.server_requests.try_recv() {
                        self.remember_request(&request)?;
                        return Ok(Some(RuntimeEvent::ServerRequest(request)));
                    }
                    if let Some(error) = self.transport.fatal_error() {
                        self.uncertain = true;
                        Err(AdapterError::UnknownOutcome(format!("event stream closed: {error}")))
                    } else { Ok(None) }
                },
            },
            request = self.transport.server_requests.recv() => match request {
                Some(request) => {
                    self.remember_request(&request)?;
                    Ok(Some(RuntimeEvent::ServerRequest(request)))
                },
                None => {
                    if let Ok(event) = self.transport.events.try_recv() {
                        return self.map_event(event).map(Some);
                    }
                    if let Some(error) = self.transport.fatal_error() {
                        self.uncertain = true;
                        Err(AdapterError::UnknownOutcome(format!("server-request stream closed: {error}")))
                    } else { Ok(None) }
                },
            },
        }
    }

    fn remember_request(&mut self, request: &crate::ServerRequest) -> Result<(), AdapterError> {
        let key = request.id.to_string();
        if self.pending_server_requests.len() >= 128
            || self.answered_requests.len() >= 4096
            || self.answered_requests.contains(&key)
            || self.pending_server_requests.contains_key(&key)
        {
            self.uncertain = true;
            return Err(AdapterError::UnknownOutcome("server request identity was reused or bounded request tracking capacity was exceeded".into()));
        }
        self.pending_server_requests.insert(key, request.clone());
        Ok(())
    }

    /// Answer only a supported request with an explicit caller decision; unsupported methods fail closed.
    pub async fn answer_server_request(
        &mut self,
        request: crate::ServerRequest,
        decision: RequestDecision,
    ) -> Result<(), AdapterError> {
        let key = request.id.to_string();
        let original = self.pending_server_requests.get(&key).ok_or_else(|| {
            AdapterError::Malformed(
                "server request is fabricated, stale, or already answered".into(),
            )
        })?;
        if original.method != request.method || original.params != request.params {
            return Err(AdapterError::Malformed(
                "server request payload differs from the original".into(),
            ));
        }
        let request = original.clone();
        let is_supported = matches!(
            request.method.as_str(),
            "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "item/tool/requestUserInput"
        );
        if is_supported {
            let actual_thread = request.params.get("threadId").and_then(Value::as_str);
            let actual_turn = request.params.get("turnId").and_then(Value::as_str);
            let expected_thread = self.thread.as_ref().map(|value| value.0.as_str());
            let expected_turn = self.active_turn.as_ref().map(|value| value.0.as_str());
            if actual_thread != expected_thread
                || actual_turn != expected_turn
                || expected_thread.is_none()
                || expected_turn.is_none()
            {
                let expected = format!("thread={expected_thread:?}, turn={expected_turn:?}");
                let actual = format!("thread={actual_thread:?}, turn={actual_turn:?}");
                self.transport
                    .respond_server_error(
                        request.id,
                        -32600,
                        "server request identity mismatch or no active turn",
                    )
                    .await?;
                self.pending_server_requests.remove(&key);
                self.answered_requests.insert(key);
                return Err(AdapterError::IdentityMismatch { expected, actual });
            }
        }
        let decision = if self.policy.mode == ApprovalMode::Unattended {
            match request.method.as_str() {
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    RequestDecision::Decline
                }
                _ => RequestDecision::Cancel,
            }
        } else {
            decision
        };
        let response = match request.method.as_str() {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                let decision = match decision {
                    RequestDecision::Accept => "accept",
                    RequestDecision::Decline => "decline",
                    RequestDecision::Cancel => "cancel",
                    RequestDecision::UserInput(_) => "cancel",
                };
                json!({"decision":decision})
            }
            "item/tool/requestUserInput" => match decision {
                RequestDecision::UserInput(answers) => {
                    let questions = request
                        .params
                        .get("questions")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            AdapterError::Malformed("user input request omitted questions".into())
                        })?;
                    let expected: HashSet<_> = questions
                        .iter()
                        .filter_map(|question| question.get("id").and_then(Value::as_str))
                        .collect();
                    let supplied: HashSet<_> = answers.answers.keys().map(String::as_str).collect();
                    if expected.is_empty()
                        || expected != supplied
                        || answers
                            .answers
                            .values()
                            .any(|answer| answer.answers.is_empty())
                    {
                        return Err(AdapterError::Malformed(
                            "user input answers must cover exactly the requested question IDs"
                                .into(),
                        ));
                    }
                    json!(answers)
                }
                RequestDecision::Cancel | RequestDecision::Decline => {
                    // Unknown isBlocking is treated conservatively as required input.
                    if request.params.get("isBlocking").and_then(Value::as_bool) != Some(false) {
                        self.input_blocked = true;
                    }
                    self.transport
                        .respond_server_error(request.id, -32800, "user input cancelled by client")
                        .await?;
                    self.pending_server_requests.remove(&key);
                    self.answered_requests.insert(key);
                    return Ok(());
                }
                RequestDecision::Accept => {
                    return Err(AdapterError::Malformed(
                        "user input requires explicit answers".into(),
                    ));
                }
            },
            _ => {
                self.transport
                    .respond_server_error(
                        request.id,
                        -32601,
                        "unsupported server request; denied by client",
                    )
                    .await?;
                self.pending_server_requests.remove(&key);
                self.answered_requests.insert(key);
                return Ok(());
            }
        };
        self.transport
            .respond_server_request(request.id, response)
            .await?;
        self.pending_server_requests.remove(&key);
        self.answered_requests.insert(key);
        Ok(())
    }

    fn map_event(&mut self, event: WireEvent) -> Result<RuntimeEvent, AdapterError> {
        let p = &event.params;
        let thread = p
            .get("threadId")
            .and_then(Value::as_str)
            .or_else(|| p.pointer("/thread/id").and_then(Value::as_str))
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
        // Resume can replay old-turn notifications after the next turn/start reply.
        // Recognize only proven terminal IDs from the owned thread, never arbitrary IDs.
        // Thread-scoped settings/status events still take their normal validation path.
        if let (Some(thread), Some(turn)) = (&thread, &turn)
            && self.thread.as_ref() == Some(thread)
            && self.active_turn.as_ref() != Some(turn)
            && self.terminal_turns.contains(turn)
            && is_historical_notification(&event.method)
        {
            return Ok(RuntimeEvent::Historical {
                method: event.method,
                thread_id: thread.clone(),
                turn_id: turn.clone(),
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
                let expected_thread = self.thread.as_ref().ok_or_else(|| {
                    AdapterError::Malformed(
                        "terminal event received before thread ownership".into(),
                    )
                })?;
                let actual_thread = thread.as_ref().ok_or_else(|| {
                    AdapterError::UnknownOutcome(
                        "turn/completed omitted threadId; active turn remains unresolved".into(),
                    )
                })?;
                if expected_thread != actual_thread {
                    return Err(AdapterError::IdentityMismatch {
                        expected: expected_thread.0.clone(),
                        actual: actual_thread.0.clone(),
                    });
                }
                let expected_turn = self.active_turn.as_ref().ok_or_else(|| {
                    AdapterError::UnknownOutcome(
                        "stale or duplicate turn/completed received without an active turn".into(),
                    )
                })?;
                let turn_value = p.get("turn").ok_or_else(|| {
                    AdapterError::UnknownOutcome(
                        "turn/completed missing turn; active turn remains unresolved".into(),
                    )
                })?;
                let id = turn_value
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AdapterError::UnknownOutcome(
                            "turn/completed missing id; active turn remains unresolved".into(),
                        )
                    })?
                    .to_owned();
                if id != expected_turn.0 {
                    return Err(AdapterError::IdentityMismatch {
                        expected: expected_turn.0.clone(),
                        actual: id,
                    });
                }
                let status = match turn_value
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                {
                    "completed" => TurnStatus::Completed,
                    "failed" => TurnStatus::Failed,
                    "interrupted" => TurnStatus::Interrupted,
                    other => {
                        return Err(AdapterError::UnknownOutcome(format!(
                            "turn/completed has invalid terminal status {other:?}; active turn remains unresolved"
                        )));
                    }
                };
                self.terminal_turns.insert(TurnId(id.clone()));
                self.active_turn = None;
                self.uncertain = self.unresolved_protocol;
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
            "thread/started" | "turn/started" | "item/started" | "item/completed" => {
                if thread.is_none() {
                    return Err(AdapterError::Malformed(format!(
                        "{} notification omitted thread identity",
                        event.method
                    )));
                }
                if event.method != "thread/started" && turn.is_none() {
                    return Err(AdapterError::Malformed(format!(
                        "{} notification omitted turn identity",
                        event.method
                    )));
                }
                if event.method == "turn/started"
                    && p.pointer("/turn/status").and_then(Value::as_str) != Some("inProgress")
                {
                    return Err(AdapterError::Malformed(
                        "turn/started has missing or invalid status".into(),
                    ));
                }
                Ok(RuntimeEvent::Metadata {
                    method: event.method,
                    thread_id: thread,
                    turn_id: turn,
                    raw: p.clone(),
                })
            }
            "thread/settings/updated" => {
                let settings = p.get("threadSettings").unwrap_or(&Value::Null);
                let effective = json!({
                    "approvalPolicy": settings.get("approvalPolicy"),
                    "cwd": settings.get("cwd"),
                    "sandbox": settings.get("sandboxPolicy"),
                });
                if thread.is_none() || thread != self.thread {
                    self.uncertain = true;
                    self.unresolved_protocol = true;
                    return Err(AdapterError::Malformed(
                        "thread settings update has no matching thread identity".into(),
                    ));
                }
                if let Err(error) = self.policy.verify(&effective, self.workspace.as_ref()) {
                    self.uncertain = true;
                    self.unresolved_protocol = true;
                    return Err(error);
                }
                self.effective_policy = Some(effective);
                Ok(RuntimeEvent::Metadata {
                    method: event.method,
                    thread_id: thread,
                    turn_id: turn,
                    raw: p.clone(),
                })
            }
            "thread/status/changed" => {
                let status = p.pointer("/status/type").and_then(Value::as_str);
                if thread.is_none()
                    || thread != self.thread
                    || !matches!(status, Some("idle" | "active"))
                {
                    self.uncertain = true;
                    self.unresolved_protocol = true;
                    return Err(AdapterError::UnknownOutcome(
                        "thread status update is unresolved or invalid".into(),
                    ));
                }
                // A status notification is not a turn completion or an admission to start a new turn.
                Ok(RuntimeEvent::Metadata {
                    method: event.method,
                    thread_id: thread,
                    turn_id: turn,
                    raw: p.clone(),
                })
            }
            // Goal state is advisory to this adapter; it is not turn completion
            // or an approval/sandbox policy change.
            "thread/goal/cleared" => {
                if thread.is_none() || thread != self.thread {
                    self.uncertain = true;
                    self.unresolved_protocol = true;
                    return Err(AdapterError::Malformed(
                        "goal notification has no matching thread identity".into(),
                    ));
                }
                Ok(RuntimeEvent::Metadata {
                    method: event.method,
                    thread_id: thread,
                    turn_id: turn,
                    raw: p.clone(),
                })
            }
            "account/rateLimits/updated" => Ok(RuntimeEvent::Metadata {
                method: event.method,
                thread_id: thread,
                turn_id: turn,
                raw: p.clone(),
            }),
            // Known informational notifications from the audited 0.173.0 schema.
            "turn/diff/updated"
            | "turn/plan/updated"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/reasoning/textDelta"
            | "item/fileChange/outputDelta"
            | "item/mcpToolCall/progress"
            | "item/fileChange/patchUpdated"
            | "item/commandExecution/terminalInteraction"
            | "item/plan/delta"
            | "thread/compacted" => Ok(RuntimeEvent::Metadata {
                method: event.method,
                thread_id: thread,
                turn_id: turn,
                raw: p.clone(),
            }),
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
                self.unresolved_protocol = true;
                self.uncertain = true;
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

    pub async fn shutdown(mut self) -> ShutdownOutcome {
        let mut outcome = ShutdownOutcome {
            interrupt_request_accepted: false,
            terminal_status: None,
        };
        if let (Some(thread), Some(turn)) = (&self.thread, &self.active_turn) {
            let thread_id = thread.0.clone();
            let turn_id = turn.0.clone();
            outcome.interrupt_request_accepted = matches!(
                tokio::time::timeout(
                    Duration::from_secs(1),
                    self.transport.request(
                        "turn/interrupt",
                        json!({"threadId":thread_id,"turnId":turn_id}),
                    ),
                )
                .await,
                Ok(Ok(_))
            );
            outcome.terminal_status = tokio::time::timeout(Duration::from_secs(2), async {
                while let Some(event) = self.transport.events.recv().await {
                    if event.method == "turn/completed"
                        && event.params.get("threadId").and_then(Value::as_str)
                            == Some(thread_id.as_str())
                        && event.params.pointer("/turn/id").and_then(Value::as_str)
                            == Some(turn_id.as_str())
                    {
                        let status = event
                            .params
                            .pointer("/turn/status")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        return match status {
                            "completed" => Some(TurnStatus::Completed),
                            "failed" => Some(TurnStatus::Failed),
                            "interrupted" => Some(TurnStatus::Interrupted),
                            _ => None,
                        };
                    }
                }
                None
            })
            .await
            .ok()
            .flatten();
        }
        self.transport.shutdown().await;
        outcome
    }
}

/// Only known turn-scoped notifications may be treated as historical. Policy
/// changes, unknown notifications and server requests are not exempted.
fn is_historical_notification(method: &str) -> bool {
    matches!(
        method,
        "thread/tokenUsage/updated"
            | "turn/started"
            | "turn/completed"
            | "turn/diff/updated"
            | "turn/plan/updated"
            | "item/started"
            | "item/completed"
            | "item/agentMessage/delta"
            | "item/agentMessage/updated"
            | "item/commandExecution/outputDelta"
            | "item/commandExecution/updated"
            | "item/commandExecution/terminalInteraction"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded"
            | "item/reasoning/textDelta"
            | "item/fileChange/outputDelta"
            | "item/fileChange/patchUpdated"
            | "item/mcpToolCall/progress"
            | "item/plan/delta"
    )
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
