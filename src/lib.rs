//! Minimal, bounded Codex App Server JSONL transport.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdout, Command},
    sync::{Mutex, mpsc, oneshot, watch},
    task::JoinHandle,
    time::timeout,
};

pub mod codex;
pub mod controls;
pub mod execution;
pub mod historical;
pub mod interaction;
pub mod outcome;
pub mod preflight;
pub mod preparation;
mod progress;
pub mod project;
pub mod publication;
pub mod queue;
pub mod repositories;
pub mod scheduler;
pub mod state;
pub mod validation;
pub mod workspace;

/// Current crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Bounds and deadlines for one supervised app-server process.
#[derive(Clone, Debug)]
pub struct TransportConfig {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub startup_timeout: Duration,
    pub request_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub max_frame_bytes: usize,
    pub max_pending_requests: usize,
    pub outbound_capacity: usize,
    pub event_capacity: usize,
    pub server_request_capacity: usize,
}

impl TransportConfig {
    pub fn new(executable: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            args: vec!["app-server".into(), "--listen".into(), "stdio://".into()],
            cwd: cwd.into(),
            startup_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_secs(3),
            max_frame_bytes: 1024 * 1024,
            max_pending_requests: 64,
            outbound_capacity: 64,
            event_capacity: 128,
            server_request_capacity: 32,
        }
    }
}

/// A transport failure. A sent request that times out or loses its connection has an unknown remote outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportError {
    pub message: String,
    pub outcome_unknown: bool,
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransportError {}

fn error(message: impl Into<String>, outcome_unknown: bool) -> TransportError {
    TransportError {
        message: message.into(),
        outcome_unknown,
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    pub method: String,
    pub params: Value,
}

#[derive(Clone, Debug)]
pub struct ServerRequest {
    pub id: Value,
    pub method: String,
    pub params: Value,
}

#[derive(Debug)]
struct Outbound {
    value: Value,
    written: oneshot::Sender<Result<(), TransportError>>,
}

type Pending = Arc<StdMutex<HashMap<String, oneshot::Sender<Result<Value, TransportError>>>>>;

struct PendingGuard {
    pending: Pending,
    key: String,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.pending
            .lock()
            .expect("pending map poisoned")
            .remove(&self.key);
    }
}

/// Owns the child process, JSONL routing tasks, and bounded event/request receivers.
pub struct Transport {
    config: TransportConfig,
    child: Mutex<Option<Child>>,
    outbound: Mutex<Option<mpsc::Sender<Outbound>>>,
    pending: Pending,
    next_id: AtomicU64,
    fatal_tx: watch::Sender<Option<TransportError>>,
    fatal_rx: watch::Receiver<Option<TransportError>>,
    pub events: mpsc::Receiver<Event>,
    pub server_requests: mpsc::Receiver<ServerRequest>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    stderr_bytes: Arc<AtomicU64>,
}

impl Transport {
    /// Spawn the configured process and complete initialize/initialized before returning.
    pub async fn connect(config: TransportConfig) -> Result<Self, TransportError> {
        if config.max_frame_bytes == 0
            || config.max_pending_requests == 0
            || config.outbound_capacity == 0
            || config.event_capacity == 0
            || config.server_request_capacity == 0
        {
            return Err(error("transport bounds must be nonzero", false));
        }
        let mut command = Command::new(&config.executable);
        command
            .args(&config.args)
            .current_dir(&config.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|e| error(format!("spawn app server: {e}"), false))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| error("child stdin unavailable", false))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| error("child stdout unavailable", false))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| error("child stderr unavailable", false))?;
        let (out_tx, out_rx) = mpsc::channel(config.outbound_capacity);
        let (event_tx, events) = mpsc::channel(config.event_capacity);
        let (request_tx, server_requests) = mpsc::channel(config.server_request_capacity);
        let (fatal_tx, fatal_rx) = watch::channel(None);
        let pending: Pending = Arc::new(StdMutex::new(HashMap::new()));
        let stderr_bytes = Arc::new(AtomicU64::new(0));
        let tasks = vec![
            tokio::spawn(writer_task(
                stdin,
                out_rx,
                fatal_tx.clone(),
                pending.clone(),
                config.max_frame_bytes,
            )),
            tokio::spawn(reader_task(
                stdout,
                config.max_frame_bytes,
                pending.clone(),
                event_tx,
                request_tx,
                fatal_tx.clone(),
            )),
            tokio::spawn(stderr_task(stderr, stderr_bytes.clone())),
        ];

        let transport = Self {
            config,
            child: Mutex::new(Some(child)),
            outbound: Mutex::new(Some(out_tx)),
            pending,
            next_id: AtomicU64::new(1),
            fatal_tx,
            fatal_rx,
            events,
            server_requests,
            tasks: Mutex::new(tasks),
            stderr_bytes,
        };

        let init = serde_json::json!({"clientInfo":{"name":"codex-orchestrator","title":"Codex Orchestrator","version":VERSION}});
        match timeout(
            transport.config.startup_timeout,
            transport.request_with_timeout("initialize", init, transport.config.startup_timeout),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                transport.shutdown().await;
                return Err(e);
            }
            Err(_) => {
                transport.shutdown().await;
                return Err(error("initialize timed out; remote outcome unknown", true));
            }
        }
        if let Err(e) = transport.notify("initialized", serde_json::json!({})).await {
            transport.shutdown().await;
            return Err(e);
        }
        Ok(transport)
    }

    /// Send a request exactly once and await its matching response.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, TransportError> {
        self.request_with_timeout(method, params, self.config.request_timeout)
            .await
    }

    async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        deadline: Duration,
    ) -> Result<Value, TransportError> {
        if let Some(failure) = self.fatal_rx.borrow().clone() {
            return Err(failure);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id_value = Value::from(id);
        let key = id_key(&id_value);
        let (reply_tx, reply_rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().expect("pending map poisoned");
            if pending.len() >= self.config.max_pending_requests {
                return Err(error("pending request limit reached", false));
            }
            pending.insert(key.clone(), reply_tx);
        }
        let _pending_guard = PendingGuard {
            pending: self.pending.clone(),
            key: key.clone(),
        };
        let message = serde_json::json!({"id":id_value,"method":method,"params":params});
        if let Err(e) = self.send_value(message).await {
            self.pending
                .lock()
                .expect("pending map poisoned")
                .remove(&key);
            return Err(e);
        }
        let mut fatal = self.fatal_rx.clone();
        if let Some(failure) = fatal.borrow().clone() {
            return Err(failure);
        }
        let result = timeout(deadline, async {
            tokio::select! {
            reply = reply_rx => reply.unwrap_or_else(|_| Err(error("request response channel closed; remote outcome unknown", true))),
            changed = fatal.changed() => {
                let _ = changed;
                Err(fatal.borrow().clone().unwrap_or_else(|| error("transport closed; remote outcome unknown", true)))
            }
            }
        }).await;
        match result {
            Ok(result) => result,
            Err(_) => Err(error(
                format!("request {method} timed out; remote outcome unknown"),
                true,
            )),
        }
    }

    /// Send a notification without a request id.
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), TransportError> {
        self.send_value(serde_json::json!({"method":method,"params":params}))
            .await
    }

    /// Respond to a routed server request. Unknown requests are never answered implicitly.
    pub async fn respond_server_request(
        &self,
        id: Value,
        result: Value,
    ) -> Result<(), TransportError> {
        self.send_value(serde_json::json!({"id":id,"result":result}))
            .await
    }

    /// Reject an unsupported server request using the JSON-RPC error response envelope.
    pub async fn respond_server_error(
        &self,
        id: Value,
        code: i64,
        message: &str,
    ) -> Result<(), TransportError> {
        self.send_value(serde_json::json!({"id":id,"error":{"code":code,"message":message}}))
            .await
    }

    pub fn stderr_bytes_drained(&self) -> u64 {
        self.stderr_bytes.load(Ordering::Relaxed)
    }

    /// Returns the terminal transport cause, if the reader or writer has failed.
    pub fn fatal_error(&self) -> Option<TransportError> {
        self.fatal_rx.borrow().clone()
    }

    async fn send_value(&self, value: Value) -> Result<(), TransportError> {
        if let Some(failure) = self.fatal_rx.borrow().clone() {
            return Err(failure);
        }
        let encoded_len = serde_json::to_vec(&value)
            .map_err(|e| error(format!("serialize protocol message: {e}"), false))?
            .len();
        if encoded_len > self.config.max_frame_bytes {
            return Err(error(
                "outbound protocol frame exceeds configured maximum",
                false,
            ));
        }
        let sender = self.outbound.lock().await.clone();
        let Some(sender) = sender else {
            return Err(error("transport is shutting down", false));
        };
        let (written_tx, written_rx) = oneshot::channel();
        let mut fatal = self.fatal_rx.clone();
        if let Some(failure) = fatal.borrow().clone() {
            return Err(failure);
        }
        let outbound = Outbound {
            value,
            written: written_tx,
        };
        let send_result = timeout(self.config.request_timeout, async {
            tokio::select! {
                result = sender.send(outbound) => result.map_err(|_| fatal.borrow().clone().unwrap_or_else(|| error("writer stopped", true))),
                changed = fatal.changed() => {
                    let _ = changed;
                    Err(fatal.borrow().clone().unwrap_or_else(|| error("transport closed", true)))
                }
            }
        }).await.map_err(|_| error("outbound queue deadline exceeded; remote outcome unknown", true))?;
        send_result?;
        timeout(self.config.request_timeout, async {
            tokio::select! {
                result = written_rx => result.unwrap_or_else(|_| Err(error("writer stopped; remote outcome unknown", true))),
                changed = fatal.changed() => {
                    let _ = changed;
                    Err(fatal.borrow().clone().unwrap_or_else(|| error("transport closed", true)))
                }
            }
        }).await.map_err(|_| error("protocol write deadline exceeded; remote outcome unknown", true))?
    }

    /// Close stdin, wait a bounded time, kill if needed, reap, and join routing tasks.
    pub async fn shutdown(self) {
        self.outbound.lock().await.take();
        let mut child_guard = self.child.lock().await;
        if let Some(child) = child_guard.as_mut()
            && timeout(self.config.shutdown_timeout, child.wait())
                .await
                .is_err()
        {
            let _ = child.kill().await;
            let _ = timeout(self.config.shutdown_timeout, child.wait()).await;
        }
        child_guard.take();
        drop(child_guard);
        let tasks = std::mem::take(&mut *self.tasks.lock().await);
        for mut task in tasks {
            if timeout(self.config.shutdown_timeout, &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        // Child::kill_on_drop is the final guard; normal callers should use shutdown().
        self.fatal_tx
            .send_replace(Some(error("transport dropped", true)));
    }
}

async fn writer_task(
    mut stdin: tokio::process::ChildStdin,
    mut rx: mpsc::Receiver<Outbound>,
    fatal: watch::Sender<Option<TransportError>>,
    pending: Pending,
    max_frame_bytes: usize,
) {
    let mut fatal_rx = fatal.subscribe();
    loop {
        if fatal_rx.borrow().is_some() {
            break;
        }
        let outbound = tokio::select! {
            biased;
            _ = fatal_rx.changed() => {
                if fatal_rx.borrow().is_some() { break; }
                continue;
            }
            outbound = rx.recv() => match outbound { Some(value) => value, None => break },
        };
        let mut bytes = match serde_json::to_vec(&outbound.value) {
            Ok(value) => value,
            Err(e) => {
                let failure = error(format!("serialize protocol message: {e}"), false);
                let _ = outbound.written.send(Err(failure.clone()));
                fail_transport(&fatal, &pending, failure).await;
                return;
            }
        };
        if bytes.len() > max_frame_bytes {
            let failure = error("outbound protocol frame exceeds configured maximum", false);
            let _ = outbound.written.send(Err(failure.clone()));
            fail_transport(&fatal, &pending, failure).await;
            return;
        }
        bytes.push(b'\n');
        if fatal_rx.borrow().is_some() {
            break;
        }
        let write_result = tokio::select! {
            biased;
            _ = fatal_rx.changed() => break,
            result = async {
                stdin.write_all(&bytes).await?;
                stdin.flush().await
            } => result,
        };
        if let Err(e) = write_result {
            let failure = error(
                format!("write protocol message: {e}; remote outcome unknown"),
                true,
            );
            let _ = outbound.written.send(Err(failure.clone()));
            fail_transport(&fatal, &pending, failure).await;
            return;
        }
        let _ = outbound.written.send(Ok(()));
    }
    let _ = stdin.shutdown().await;
}

async fn reader_task(
    stdout: ChildStdout,
    max_frame_bytes: usize,
    pending: Pending,
    events: mpsc::Sender<Event>,
    requests: mpsc::Sender<ServerRequest>,
    fatal: watch::Sender<Option<TransportError>>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        let frame = match read_frame(&mut reader, max_frame_bytes).await {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                fail_transport(
                    &fatal,
                    &pending,
                    error(
                        "unexpected EOF from app server; remote outcome unknown",
                        true,
                    ),
                )
                .await;
                return;
            }
            Err(e) => {
                fail_transport(&fatal, &pending, e).await;
                return;
            }
        };
        let value: Value = match serde_json::from_slice::<Value>(&frame) {
            Ok(value) if value.is_object() => value,
            Ok(_) => {
                fail_transport(
                    &fatal,
                    &pending,
                    error("protocol frame must be a JSON object", true),
                )
                .await;
                return;
            }
            Err(e) => {
                fail_transport(
                    &fatal,
                    &pending,
                    error(format!("malformed protocol frame: {e}"), true),
                )
                .await;
                return;
            }
        };
        if value.get("method").and_then(Value::as_str).is_some() {
            let method = value["method"].as_str().unwrap_or_default().to_owned();
            let params = value.get("params").cloned().unwrap_or(Value::Null);
            if let Some(id) = value.get("id") {
                if requests
                    .try_send(ServerRequest {
                        id: id.clone(),
                        method,
                        params,
                    })
                    .is_err()
                {
                    fail_transport(
                        &fatal,
                        &pending,
                        error(
                            "server-request queue overloaded; transport failed explicitly",
                            true,
                        ),
                    )
                    .await;
                    return;
                }
            } else if events.try_send(Event { method, params }).is_err() {
                fail_transport(
                    &fatal,
                    &pending,
                    error(
                        "event queue overloaded; critical event delivery failed",
                        true,
                    ),
                )
                .await;
                return;
            }
        } else if let Some(id) = value.get("id") {
            let key = id_key(id);
            if let Some(sender) = pending.lock().expect("pending map poisoned").remove(&key) {
                let response = if let Some(result) = value.get("result") {
                    Ok(result.clone())
                } else if let Some(err) = value.get("error") {
                    Err(error(
                        format!(
                            "app-server request error: {}",
                            err.get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown error")
                        ),
                        false,
                    ))
                } else {
                    Err(error("response missing result/error", true))
                };
                let _ = sender.send(response);
            }
        } else {
            fail_transport(
                &fatal,
                &pending,
                error("unknown protocol message shape", true),
            )
            .await;
            return;
        }
    }
}

async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    max: usize,
) -> Result<Option<Vec<u8>>, TransportError> {
    let mut frame = Vec::with_capacity(max.min(8192));
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| error(format!("read protocol stream: {e}"), true))?;
        if available.is_empty() {
            if frame.is_empty() {
                return Ok(None);
            }
            return Err(error("EOF inside protocol frame", true));
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if frame.len() + count > max + 1 {
            return Err(error("protocol frame exceeds configured maximum", true));
        }
        frame.extend_from_slice(&available[..count]);
        reader.consume(count);
        if newline.is_some() {
            frame.pop();
            if frame.last() == Some(&b'\r') {
                frame.pop();
            }
            return Ok(Some(frame));
        }
    }
}

async fn stderr_task(mut stderr: ChildStderr, count: Arc<AtomicU64>) {
    let mut buffer = [0u8; 4096];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                count.fetch_add(n as u64, Ordering::Relaxed);
            }
        }
    }
}

async fn fail_transport(
    fatal: &watch::Sender<Option<TransportError>>,
    pending: &Pending,
    failure: TransportError,
) {
    // Retain the first terminal cause even if both I/O tasks fail.
    fatal.send_if_modified(|current| {
        if current.is_some() {
            false
        } else {
            *current = Some(failure.clone());
            true
        }
    });
    let failure = fatal.borrow().clone().unwrap_or(failure);
    let mut pending = pending.lock().expect("pending map poisoned");
    for (_, sender) in pending.drain() {
        let _ = sender.send(Err(failure.clone()));
    }
}

fn id_key(id: &Value) -> String {
    match id {
        Value::String(value) => format!("s:{value}"),
        _ => format!("n:{id}"),
    }
}

/// Wire response shape for callers that prefer typed envelope parsing.
#[derive(Debug, Deserialize, Serialize)]
pub struct ResponseEnvelope<T> {
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ProtocolError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}
