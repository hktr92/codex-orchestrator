//! Repository-scoped durable execution records and Python-compatible exclusion.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

pub const SCHEMA_VERSION: i64 = 9;

pub const MAX_LOG_EVENTS: i64 = 1000;
pub const MAX_LOG_DETAIL_BYTES: usize = 2048;

#[derive(Clone, Debug, serde::Serialize)]
pub struct ExecutionSummary {
    pub task_id: String,
    pub execution_id: String,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub wall_time_ms: i64,
    pub validation_time_ms: Option<i64>,
    pub attempt_id: Option<String>,
    pub runtime_session_id: Option<String>,
    pub provider_session_id: Option<String>,
    pub provider_turn_id: Option<String>,
    pub input_tokens: Option<i64>,
    pub cached_input_tokens: Option<i64>,
    pub uncached_input_tokens: Option<i64>,
    pub cache_hit_percent: Option<f64>,
    pub output_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub usage_completeness: String,
    pub validation_status: Option<String>,
    pub human_acceptance: Option<String>,
    pub provenance: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ExecutionLogEvent {
    pub id: i64,
    pub execution_id: String,
    pub task_id: String,
    pub attempt_id: Option<String>,
    pub runtime_session_id: Option<String>,
    pub provider_session_id: Option<String>,
    pub provider_turn_id: Option<String>,
    pub created_at: i64,
    pub phase: String,
    pub outcome: String,
    pub detail: Option<String>,
}

#[derive(Debug)]
pub enum StateError {
    Io(io::Error),
    Sql(rusqlite::Error),
    Git(String),
    InvalidTransition {
        entity: &'static str,
        from: String,
        to: String,
    },
    UnsupportedPlatform,
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Sql(error) => write!(f, "SQLite error: {error}"),
            Self::Git(message) => write!(f, "Git error: {message}"),
            Self::InvalidTransition { entity, from, to } => {
                write!(f, "invalid {entity} transition: {from} -> {to}")
            }
            Self::UnsupportedPlatform => {
                f.write_str("repository locking is supported only on POSIX platforms")
            }
        }
    }
}

impl std::error::Error for StateError {}
impl From<io::Error> for StateError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
impl From<rusqlite::Error> for StateError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Sql(value)
    }
}

/// Distinguishes confirmed terminal outcomes from an interrupted or unknowable run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionStatus {
    Queued,
    Running,
    AgentSucceeded,
    AgentFailed,
    Unknown,
    Interrupted,
    Validated,
    ValidationFailed,
}
impl ExecutionStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::AgentSucceeded => "agent_succeeded",
            Self::AgentFailed => "agent_failed",
            Self::Unknown => "unknown",
            Self::Interrupted => "interrupted",
            Self::Validated => "validated",
            Self::ValidationFailed => "validation_failed",
        }
    }
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "agent_succeeded" => Self::AgentSucceeded,
            "agent_failed" => Self::AgentFailed,
            "unknown" => Self::Unknown,
            "interrupted" => Self::Interrupted,
            "validated" => Self::Validated,
            "validation_failed" => Self::ValidationFailed,
            _ => return None,
        })
    }
    fn permits(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Queued, Self::Running)
                | (
                    Self::Running,
                    Self::AgentSucceeded | Self::AgentFailed | Self::Unknown | Self::Interrupted
                )
                | (Self::AgentSucceeded, Self::ValidationFailed)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptStatus {
    Running,
    Succeeded,
    Failed,
    Unknown,
    Interrupted,
}
impl AttemptStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Interrupted => "interrupted",
        }
    }
    fn permits(self, next: Self) -> bool {
        self == Self::Running && next != Self::Running
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeStatus {
    Running,
    Completed,
    Failed,
    Unknown,
    Interrupted,
}
impl RuntimeStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Interrupted => "interrupted",
        }
    }
    fn permits(self, next: Self) -> bool {
        self == Self::Running && next != Self::Running
    }
}

/// Snapshot fields are nullable because a missing provider value is not zero.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageSnapshot {
    pub input_tokens: Option<i64>,
    pub cached_input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryPaths {
    pub common_dir: PathBuf,
    pub state_dir: PathBuf,
    pub database: PathBuf,
    pub lock: PathBuf,
}

pub struct ExecutionRecord<'a> {
    pub id: &'a str,
    pub workspace_id: &'a str,
    pub task_revision_id: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub policy: &'a str,
    pub code_head: Option<&'a str>,
}

pub struct ValidationRecord<'a> {
    pub id: &'a str,
    pub execution_id: &'a str,
    pub task_revision_id: &'a str,
    pub policy_revision: &'a str,
    pub code_head: &'a str,
    pub command: &'a str,
    pub exit_code: Option<i64>,
    pub evidence: &'a [u8],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationContext {
    pub execution_id: String,
    pub status: String,
    pub project_root: String,
    pub workspace_id: String,
    pub workspace_path: String,
    pub branch: String,
    pub initial_head: String,
    pub policy_snapshot: String,
    pub task_id: String,
    pub task_revision_id: String,
    pub spec_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryContext {
    pub execution_id: String,
    pub status: String,
    pub project_root: String,
    pub workspace_id: String,
    pub workspace_path: String,
    pub branch: String,
    pub initial_head: String,
    pub task_id: String,
    pub task_revision_id: String,
    pub spec_bytes: Vec<u8>,
    pub policy_snapshot: String,
    pub runtime_session_id: String,
    pub provider_session_id: Option<String>,
    pub attempt_id: String,
    pub provider_turn_record_id: String,
    pub provider_turn_id: Option<String>,
    pub runtime_status: String,
    pub turn_status: String,
}

pub struct RepositoryState {
    paths: RepositoryPaths,
    connection: Connection,
}

impl RepositoryState {
    /// Resolve common Git metadata with Git itself, including linked worktrees and relative gitdirs.
    pub fn open(repository: impl AsRef<Path>) -> Result<Self, StateError> {
        let common_dir = git_common_dir(repository.as_ref())?;
        Self::open_common_dir(common_dir)
    }

    /// Open an existing repository state database without creating directories or migrating it.
    pub fn open_read_only(repository: impl AsRef<Path>) -> Result<Option<Self>, StateError> {
        let common_dir = git_common_dir(repository.as_ref())?;
        let state_dir = common_dir.join("orchestrator-task-state");
        let database = state_dir.join("runtime.sqlite3");
        if !database.is_file() {
            return Ok(None);
        }
        let paths = RepositoryPaths {
            common_dir,
            state_dir,
            database: database.clone(),
            lock: database.parent().unwrap().join("runner.lock"),
        };
        let connection =
            Connection::open_with_flags(&database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(Some(Self { paths, connection }))
    }

    /// Open against an already-resolved common directory; useful for deterministic isolated tests.
    pub fn open_common_dir(common_dir: impl AsRef<Path>) -> Result<Self, StateError> {
        let common_dir = common_dir.as_ref().canonicalize()?;
        let state_dir = common_dir.join("orchestrator-task-state");
        fs::create_dir_all(&state_dir)?;
        let paths = RepositoryPaths {
            database: state_dir.join("runtime.sqlite3"),
            lock: state_dir.join("runner.lock"),
            common_dir,
            state_dir,
        };
        let mut connection = Connection::open(&paths.database)?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&mut connection)?;
        Ok(Self { paths, connection })
    }

    /// Acquire repository exclusion before opening/migrating mutable state.
    pub fn lock_repository(repository: impl AsRef<Path>) -> Result<RepositoryLock, StateError> {
        let directory = git_common_dir(repository.as_ref())?.join("orchestrator-task-state");
        fs::create_dir_all(&directory)?;
        RepositoryLock::try_acquire(&directory.join("runner.lock"))
    }

    pub fn paths(&self) -> &RepositoryPaths {
        &self.paths
    }

    /// Import the legacy task.py database without ever opening it for writing.
    pub fn import_legacy(&mut self, source: &Path) -> Result<LegacyImportSummary, StateError> {
        import_legacy_rows(&mut self.connection, source)
    }

    pub fn legacy_imports(&self) -> Result<Vec<LegacyImportSummary>, StateError> {
        let exists: bool = self.connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_imports')", [], |row| row.get(0))?;
        if !exists {
            return Ok(Vec::new());
        }
        let mut statement = self.connection.prepare("SELECT source_identity, source_sha256, row_digest, runs_count, turns_count, verified_count, orphan_turns, imported_at, rows_json FROM legacy_imports ORDER BY imported_at")?;
        let rows = statement.query_map([], |row| {
            let raw: String = row.get(8)?;
            Ok((
                LegacyImportSummary {
                    source_identity: row.get(0)?,
                    source_sha256: row.get(1)?,
                    row_digest: row.get(2)?,
                    runs: row.get(3)?,
                    turns: row.get(4)?,
                    verified: row.get(5)?,
                    orphan_turns: row.get(6)?,
                    imported_at: row.get(7)?,
                    already_imported: true,
                    rows: serde_json::Value::Null,
                },
                raw,
            ))
        })?;
        rows.map(|row| {
            let (mut summary, raw) = row?;
            summary.rows =
                serde_json::from_str(&raw).map_err(|error| StateError::Git(error.to_string()))?;
            Ok(summary)
        })
        .collect()
    }

    /// Acquire exactly the lock file and flock mode used by task.py. The file is never removed.
    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn try_lock(&self) -> Result<RepositoryLock, StateError> {
        RepositoryLock::try_acquire(&self.paths.lock)
    }

    pub fn create_project(&mut self, id: &str, root: &str) -> Result<(), StateError> {
        self.connection.execute(
            "INSERT INTO projects(id, root_path, created_at) VALUES (?1, ?2, ?3)",
            params![id, root, now_ms()?],
        )?;
        Ok(())
    }

    pub fn create_workspace(
        &mut self,
        id: &str,
        project_id: &str,
        path: &str,
        branch: Option<&str>,
        base_commit: Option<&str>,
    ) -> Result<(), StateError> {
        self.connection.execute("INSERT INTO workspaces(id, project_id, path, branch, base_commit, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![id, project_id, path, branch, base_commit, now_ms()?])?;
        Ok(())
    }

    pub fn create_task_revision(
        &mut self,
        id: &str,
        project_id: &str,
        task_id: &str,
        revision: &str,
        spec_bytes: &[u8],
        policy_revision: &str,
    ) -> Result<(), StateError> {
        self.connection.execute("INSERT INTO task_revisions(id, project_id, task_id, revision, spec_bytes, policy_revision, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", params![id, project_id, task_id, revision, spec_bytes, policy_revision, now_ms()?])?;
        Ok(())
    }

    pub fn create_execution(&mut self, record: ExecutionRecord<'_>) -> Result<(), StateError> {
        self.connection.execute("INSERT INTO executions(id, workspace_id, task_revision_id, status, effective_model, effective_effort, policy_snapshot, code_head, created_at, updated_at) VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?6, ?7, ?8, ?8)", params![record.id, record.workspace_id, record.task_revision_id, record.model, record.effort, record.policy, record.code_head, now_ms()?])?;
        Ok(())
    }

    pub fn transition_execution(
        &mut self,
        id: &str,
        next: ExecutionStatus,
    ) -> Result<(), StateError> {
        let tx = self.connection.transaction()?;
        let current: Option<String> = tx
            .query_row("SELECT status FROM executions WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        transition(
            "execution",
            current,
            next.as_str(),
            ExecutionStatus::parse,
            ExecutionStatus::permits,
        )?;
        tx.execute(
            "UPDATE executions SET status=?2, updated_at=?3 WHERE id=?1",
            params![id, next.as_str(), now_ms()?],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn create_attempt(
        &mut self,
        id: &str,
        execution_id: &str,
        ordinal: i64,
    ) -> Result<(), StateError> {
        self.connection.execute("INSERT INTO attempts(id, execution_id, ordinal, status, created_at, updated_at) VALUES (?1, ?2, ?3, 'running', ?4, ?4)", params![id, execution_id, ordinal, now_ms()?])?;
        Ok(())
    }

    pub fn transition_attempt(&mut self, id: &str, next: AttemptStatus) -> Result<(), StateError> {
        let tx = self.connection.transaction()?;
        let current: Option<String> = tx
            .query_row("SELECT status FROM attempts WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        transition(
            "attempt",
            current,
            next.as_str(),
            parse_attempt,
            AttemptStatus::permits,
        )?;
        tx.execute(
            "UPDATE attempts SET status=?2, updated_at=?3 WHERE id=?1",
            params![id, next.as_str(), now_ms()?],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn create_runtime_session(
        &mut self,
        id: &str,
        execution_id: &str,
        attempt_id: &str,
        provider: &str,
    ) -> Result<(), StateError> {
        self.connection.execute("INSERT INTO runtime_sessions(id, execution_id, attempt_id, provider, status, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?5)", params![id, execution_id, attempt_id, provider, now_ms()?])?;
        Ok(())
    }

    pub fn set_runtime_session_id(
        &mut self,
        id: &str,
        provider_session_id: &str,
    ) -> Result<(), StateError> {
        self.connection.execute(
            "UPDATE runtime_sessions SET provider_session_id=?2, updated_at=?3 WHERE id=?1",
            params![id, provider_session_id, now_ms()?],
        )?;
        ensure_updated("runtime session", self.connection.changes())?;
        Ok(())
    }

    pub fn transition_runtime_session(
        &mut self,
        id: &str,
        next: RuntimeStatus,
    ) -> Result<(), StateError> {
        transition_row(
            &mut self.connection,
            "runtime session",
            "runtime_sessions",
            id,
            next.as_str(),
            parse_runtime,
            RuntimeStatus::permits,
        )?;
        Ok(())
    }

    pub fn create_provider_turn(
        &mut self,
        id: &str,
        session_id: &str,
        ordinal: i64,
        provider_turn_id: Option<&str>,
    ) -> Result<(), StateError> {
        self.connection.execute("INSERT INTO provider_turns(id, runtime_session_id, ordinal, provider_turn_id, status, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?5)", params![id, session_id, ordinal, provider_turn_id, now_ms()?])?;
        Ok(())
    }

    pub fn set_provider_turn_id(
        &mut self,
        id: &str,
        provider_turn_id: &str,
    ) -> Result<(), StateError> {
        self.connection.execute(
            "UPDATE provider_turns SET provider_turn_id=?2, updated_at=?3 WHERE id=?1",
            params![id, provider_turn_id, now_ms()?],
        )?;
        ensure_updated("provider turn", self.connection.changes())?;
        Ok(())
    }

    pub fn record_turn_usage(
        &mut self,
        id: &str,
        last: &UsageSnapshot,
        cumulative: &UsageSnapshot,
    ) -> Result<(), StateError> {
        self.connection.execute("UPDATE provider_turns SET last_input_tokens=?2,last_cached_input_tokens=?3,last_output_tokens=?4,last_reasoning_tokens=?5,last_total_tokens=?6,cumulative_input_tokens=COALESCE(MAX(cumulative_input_tokens,?7),cumulative_input_tokens,?7),cumulative_cached_input_tokens=COALESCE(MAX(cumulative_cached_input_tokens,?8),cumulative_cached_input_tokens,?8),cumulative_output_tokens=COALESCE(MAX(cumulative_output_tokens,?9),cumulative_output_tokens,?9),cumulative_reasoning_tokens=COALESCE(MAX(cumulative_reasoning_tokens,?10),cumulative_reasoning_tokens,?10),cumulative_total_tokens=COALESCE(MAX(cumulative_total_tokens,?11),cumulative_total_tokens,?11),updated_at=?12 WHERE id=?1", params![id,last.input_tokens,last.cached_input_tokens,last.output_tokens,last.reasoning_tokens,last.total_tokens,cumulative.input_tokens,cumulative.cached_input_tokens,cumulative.output_tokens,cumulative.reasoning_tokens,cumulative.total_tokens,now_ms()?])?;
        ensure_updated("provider turn", self.connection.changes())?;
        Ok(())
    }

    /// Append sanitized progress metadata. A log failure is intentionally independent of state transitions.
    pub fn record_event(
        &mut self,
        execution_id: &str,
        phase: &str,
        outcome: &str,
        detail: Option<&str>,
    ) -> Result<(), StateError> {
        let detail = detail.map(redact_and_bound);
        let inserted=self.connection.execute(
            "INSERT INTO execution_events(execution_id,phase,outcome,detail,created_at,attempt_id,runtime_session_id,provider_session_id,provider_turn_id) SELECT ?1,?2,?3,?4,?5,(SELECT a.id FROM attempts a WHERE a.execution_id=e.id ORDER BY a.ordinal DESC LIMIT 1),(SELECT rs.id FROM runtime_sessions rs WHERE rs.execution_id=e.id ORDER BY rs.created_at DESC LIMIT 1),(SELECT rs.provider_session_id FROM runtime_sessions rs WHERE rs.execution_id=e.id ORDER BY rs.created_at DESC LIMIT 1),(SELECT pt.provider_turn_id FROM provider_turns pt JOIN runtime_sessions rs ON rs.id=pt.runtime_session_id JOIN attempts a ON a.id=rs.attempt_id WHERE rs.execution_id=e.id ORDER BY a.ordinal DESC,pt.ordinal DESC LIMIT 1) FROM executions e WHERE e.id=?1",
            params![execution_id, phase, outcome, detail, now_ms()?],
        )?;
        ensure_updated("execution event", inserted as u64)?;
        self.connection.execute(
            "DELETE FROM execution_events WHERE execution_id=?1 AND id NOT IN (SELECT id FROM execution_events WHERE execution_id=?1 ORDER BY id DESC LIMIT ?2)",
            params![execution_id, MAX_LOG_EVENTS],
        )?;
        Ok(())
    }

    pub fn recent_events(
        &self,
        execution_id: Option<&str>,
        task_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<ExecutionLogEvent>, StateError> {
        let mut statement = self.connection.prepare("SELECT ev.id,ev.execution_id,tr.task_id,ev.attempt_id,ev.runtime_session_id,ev.provider_session_id,ev.provider_turn_id,ev.created_at,ev.phase,ev.outcome,ev.detail FROM execution_events ev JOIN executions e ON e.id=ev.execution_id JOIN task_revisions tr ON tr.id=e.task_revision_id WHERE (?1 IS NULL OR ev.execution_id=?1) AND (?2 IS NULL OR tr.task_id=?2) ORDER BY ev.id DESC LIMIT ?3")?;
        let rows = statement.query_map(
            params![execution_id, task_id, limit.clamp(1, MAX_LOG_EVENTS)],
            |row| {
                Ok(ExecutionLogEvent {
                    id: row.get(0)?,
                    execution_id: row.get(1)?,
                    task_id: row.get(2)?,
                    attempt_id: row.get(3)?,
                    runtime_session_id: row.get(4)?,
                    provider_session_id: row.get(5)?,
                    provider_turn_id: row.get(6)?,
                    created_at: row.get(7)?,
                    phase: row.get(8)?,
                    outcome: row.get(9)?,
                    detail: row.get(10)?,
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StateError::Sql)
    }

    pub fn execution_summaries(
        &self,
        task_id: Option<&str>,
    ) -> Result<Vec<ExecutionSummary>, StateError> {
        let sql = "SELECT tr.task_id,e.id,CASE WHEN EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id) THEN 'abandoned' ELSE e.status END,e.created_at,e.updated_at,COALESCE((SELECT MAX(rs.updated_at)-MIN(rs.created_at) FROM runtime_sessions rs WHERE rs.execution_id=e.id),e.updated_at-e.created_at), NULL, (SELECT a.id FROM attempts a WHERE a.execution_id=e.id ORDER BY ordinal DESC LIMIT 1), (SELECT rs.id FROM runtime_sessions rs WHERE rs.execution_id=e.id ORDER BY rs.created_at DESC LIMIT 1), (SELECT rs.provider_session_id FROM runtime_sessions rs WHERE rs.execution_id=e.id ORDER BY rs.created_at DESC LIMIT 1), (SELECT pt.provider_turn_id FROM provider_turns pt JOIN runtime_sessions rs ON rs.id=pt.runtime_session_id JOIN attempts a ON a.id=rs.attempt_id WHERE rs.execution_id=e.id ORDER BY a.ordinal DESC,pt.ordinal DESC LIMIT 1), NULL, NULL, NULL, NULL, NULL, CASE WHEN e.status='validated' THEN 'passed' WHEN e.status='validation_failed' THEN 'failed' END,NULL,'native' FROM executions e JOIN task_revisions tr ON tr.id=e.task_revision_id WHERE (?1 IS NULL OR tr.task_id=?1) ORDER BY e.created_at";
        let sql = self.abandonment_aware_sql(sql)?;
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map([task_id], |r| {
            Ok(ExecutionSummary {
                task_id: r.get(0)?,
                execution_id: r.get(1)?,
                status: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
                wall_time_ms: r.get(5)?,
                validation_time_ms: r.get(6)?,
                attempt_id: r.get(7)?,
                runtime_session_id: r.get(8)?,
                provider_session_id: r.get(9)?,
                provider_turn_id: r.get(10)?,
                input_tokens: r.get(11)?,
                cached_input_tokens: r.get(12)?,
                uncached_input_tokens: None,
                cache_hit_percent: None,
                output_tokens: r.get(13)?,
                reasoning_tokens: r.get(14)?,
                total_tokens: r.get(15)?,
                usage_completeness: "partial".into(),
                validation_status: r.get(16)?,
                human_acceptance: r.get(17)?,
                provenance: r.get(18)?,
            })
        })?;
        let mut rows = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(StateError::Sql)?;
        for row in &mut rows {
            let usage = self.aggregate_usage(&row.execution_id)?;
            row.input_tokens = usage.input_tokens;
            row.cached_input_tokens = usage.cached_input_tokens;
            row.output_tokens = usage.output_tokens;
            row.reasoning_tokens = usage.reasoning_tokens;
            row.total_tokens = usage.total_tokens;
            row.uncached_input_tokens = row
                .input_tokens
                .zip(row.cached_input_tokens)
                .map(|(input, cached)| input.saturating_sub(cached).max(0));
            row.cache_hit_percent = row
                .input_tokens
                .zip(row.cached_input_tokens)
                .filter(|(input, _)| *input > 0)
                .map(|(input, cached)| (cached as f64 * 100.0) / input as f64);
            row.usage_completeness = if [
                row.input_tokens,
                row.cached_input_tokens,
                row.output_tokens,
                row.reasoning_tokens,
                row.total_tokens,
            ]
            .iter()
            .all(Option::is_some)
            {
                "complete"
            } else {
                "partial"
            }
            .into();
            row.validation_time_ms = self.validation_duration_ms(&row.execution_id)?;
        }
        Ok(rows)
    }

    fn abandonment_aware_sql(&self, sql: &str) -> Result<String, StateError> {
        let exists:bool=self.connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='abandoned_executions')",[],|r|r.get(0))?;
        Ok(if exists {
            sql.to_owned()
        } else {
            sql.replace("CASE WHEN EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id) THEN 'abandoned' ELSE e.status END","e.status")
        })
    }

    fn aggregate_usage(&self, execution_id: &str) -> Result<UsageSnapshot, StateError> {
        // Rank within a provider thread across local attempts; unknown identities
        // remain distinct. A missing latest observation prevents a complete total.
        let mut statement=self.connection.prepare("WITH ranked AS (SELECT pt.cumulative_input_tokens i,pt.cumulative_cached_input_tokens c,pt.cumulative_output_tokens o,pt.cumulative_reasoning_tokens r,pt.cumulative_total_tokens t,ROW_NUMBER() OVER (PARTITION BY rs.provider,rs.provider_session_id IS NULL,COALESCE(rs.provider_session_id,rs.id) ORDER BY a.ordinal DESC,pt.ordinal DESC,pt.id DESC) n FROM runtime_sessions rs JOIN attempts a ON a.id=rs.attempt_id LEFT JOIN provider_turns pt ON pt.runtime_session_id=rs.id WHERE rs.execution_id=?1) SELECT CASE WHEN COUNT(*)=COUNT(i) THEN SUM(i) END,CASE WHEN COUNT(*)=COUNT(c) THEN SUM(c) END,CASE WHEN COUNT(*)=COUNT(o) THEN SUM(o) END,CASE WHEN COUNT(*)=COUNT(r) THEN SUM(r) END,CASE WHEN COUNT(*)=COUNT(t) THEN SUM(t) END FROM ranked WHERE n=1")?;
        let usage = statement.query_row([execution_id], |r| {
            Ok(UsageSnapshot {
                input_tokens: r.get(0)?,
                cached_input_tokens: r.get(1)?,
                output_tokens: r.get(2)?,
                reasoning_tokens: r.get(3)?,
                total_tokens: r.get(4)?,
            })
        })?;
        Ok(usage)
    }

    fn validation_duration_ms(&self, execution_id: &str) -> Result<Option<i64>, StateError> {
        let mut statement = self
            .connection
            .prepare("SELECT evidence FROM validation_evidence WHERE execution_id=?1")?;
        let evidence = statement.query_map([execution_id], |row| row.get::<_, Vec<u8>>(0))?;
        let mut total = 0_i64;
        let mut found = false;
        for blob in evidence {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&blob?) else {
                continue;
            };
            for phase in ["candidate_commands", "committed_commands"] {
                if let Some(commands) = value.get(phase).and_then(serde_json::Value::as_array) {
                    for command in commands {
                        if let Some(ms) = command
                            .get("duration_ms")
                            .and_then(serde_json::Value::as_u64)
                            .and_then(|ms| i64::try_from(ms).ok())
                        {
                            total = total.saturating_add(ms);
                            found = true;
                        }
                    }
                }
            }
        }
        Ok(found.then_some(total))
    }

    pub fn transition_provider_turn(
        &mut self,
        id: &str,
        next: RuntimeStatus,
    ) -> Result<(), StateError> {
        transition_row(
            &mut self.connection,
            "provider turn",
            "provider_turns",
            id,
            next.as_str(),
            parse_runtime,
            RuntimeStatus::permits,
        )?;
        Ok(())
    }

    pub fn record_validation(&mut self, record: ValidationRecord<'_>) -> Result<(), StateError> {
        let tx = self.connection.transaction()?;
        let bound_revision: Option<String> = tx
            .query_row(
                "SELECT task_revision_id FROM executions WHERE id=?1",
                [record.execution_id],
                |r| r.get(0),
            )
            .optional()?;
        if bound_revision.as_deref() != Some(record.task_revision_id) {
            return Err(StateError::Git(
                "validation evidence task revision does not match execution".into(),
            ));
        }
        let current: Option<String> = tx
            .query_row(
                "SELECT status FROM executions WHERE id=?1",
                [record.execution_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(exit_code) = record.exit_code
            && !matches!(
                current.as_deref().and_then(ExecutionStatus::parse),
                Some(ExecutionStatus::AgentSucceeded | ExecutionStatus::ValidationFailed)
            )
        {
            return Err(StateError::InvalidTransition {
                entity: "execution",
                from: current.unwrap_or_else(|| "missing".into()),
                to: if exit_code == 0 {
                    "validated"
                } else {
                    "validation_failed"
                }
                .into(),
            });
        }
        tx.execute("INSERT INTO validation_evidence(id, execution_id, task_revision_id, policy_revision, code_head, command, exit_code, evidence, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)", params![record.id, record.execution_id, record.task_revision_id, record.policy_revision, record.code_head, record.command, record.exit_code, record.evidence, now_ms()?])?;
        if let Some(exit_code) = record.exit_code {
            let status = if exit_code == 0 {
                "validated"
            } else {
                "validation_failed"
            };
            tx.execute(
                "UPDATE executions SET status=?2, updated_at=?3 WHERE id=?1",
                params![record.execution_id, status, now_ms()?],
            )?;
        }
        if record.exit_code == Some(0) {
            tx.execute("INSERT INTO publication(branch,head,status) SELECT w.branch,?2,'pending' FROM executions e JOIN workspaces w ON w.id=e.workspace_id WHERE e.id=?1 AND w.branch LIKE 'batch/%' ON CONFLICT(branch) DO UPDATE SET head=excluded.head,status='pending',detail=NULL",params![record.execution_id,record.code_head])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn validation_context(
        &self,
        execution_id: &str,
    ) -> Result<Option<ValidationContext>, StateError> {
        let sql=self.abandonment_aware_sql("SELECT e.id,CASE WHEN EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id) THEN 'abandoned' ELSE e.status END,p.root_path,w.id,w.path,w.branch,e.code_head,tr.task_id,tr.id,tr.revision,e.policy_snapshot FROM executions e JOIN workspaces w ON w.id=e.workspace_id JOIN projects p ON p.id=w.project_id JOIN task_revisions tr ON tr.id=e.task_revision_id WHERE e.id=?1")?;
        let context = self
            .connection
            .query_row(&sql, [execution_id], |row| {
                Ok(ValidationContext {
                    execution_id: row.get(0)?,
                    status: row.get(1)?,
                    project_root: row.get(2)?,
                    workspace_id: row.get(3)?,
                    workspace_path: row.get(4)?,
                    branch: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    initial_head: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                    task_id: row.get(7)?,
                    task_revision_id: row.get(8)?,
                    spec_sha256: row.get(9)?,
                    policy_snapshot: row.get(10)?,
                })
            })
            .optional()?;
        Ok(context)
    }

    pub fn execution_status(&self, id: &str) -> Result<Option<ExecutionStatus>, StateError> {
        let status: Option<String> = self
            .connection
            .query_row("SELECT status FROM executions WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(status.as_deref().and_then(ExecutionStatus::parse))
    }

    /// Read-only record count helper, also useful to confirm transactions left no partial rows.
    pub fn count(&self, table: &str) -> Result<i64, StateError> {
        const TABLES: &[&str] = &[
            "projects",
            "workspaces",
            "task_revisions",
            "executions",
            "attempts",
            "runtime_sessions",
            "provider_turns",
            "validation_evidence",
            "validation_failures",
            "validation_failure_history",
            "historical_evidence",
            "publication",
            "abandoned_executions",
            "execution_events",
        ];
        if !TABLES.contains(&table) {
            return Err(StateError::Git("unsupported state table".into()));
        }
        Ok(self
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })?)
    }

    pub fn record_exists(&self, table: &str, id: &str) -> Result<bool, StateError> {
        const TABLES: &[&str] = &["projects", "workspaces", "task_revisions"];
        if !TABLES.contains(&table) {
            return Err(StateError::Git("unsupported state table".into()));
        }
        Ok(self.connection.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
            [id],
            |row| row.get(0),
        )?)
    }

    /// A completed agent turn still owns its candidate until validation resolves it.
    pub fn has_unresolved_workspace_execution(
        &self,
        workspace_id: &str,
        workspace_path: &Path,
    ) -> Result<bool, StateError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM executions e JOIN workspaces w ON w.id=e.workspace_id WHERE (w.id=?1 OR w.path=?2) AND e.status IN ('running','unknown','agent_succeeded','validation_failed','interrupted','queued') AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id))",
            params![workspace_id, workspace_path.to_string_lossy().as_ref()],
            |row| row.get(0),
        )?)
    }

    /// Bind candidate contents and successful agent status in one transaction.
    pub(crate) fn complete_candidate(
        &mut self,
        execution_id: &str,
        digest: &str,
    ) -> Result<(), StateError> {
        let tx = self.connection.transaction()?;
        let (status, policy): (String, String) = tx.query_row(
            "SELECT status, policy_snapshot FROM executions WHERE id=?1",
            [execution_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        transition(
            "execution",
            Some(status),
            "agent_succeeded",
            ExecutionStatus::parse,
            ExecutionStatus::permits,
        )?;
        let mut policy: serde_json::Value =
            serde_json::from_str(&policy).map_err(|error| StateError::Git(error.to_string()))?;
        policy["candidate_sha256"] = serde_json::json!(digest);
        tx.execute(
            "UPDATE executions SET status='agent_succeeded', policy_snapshot=?2, updated_at=?3 WHERE id=?1",
            params![execution_id, policy.to_string(), now_ms()?],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A failed admitted validation is durable but is not verified evidence.
    pub(crate) fn record_validation_failure(
        &mut self,
        execution_id: &str,
        evidence: &[u8],
    ) -> Result<(), StateError> {
        let tx = self.connection.transaction()?;
        let status: String = tx.query_row(
            "SELECT status FROM executions WHERE id=?1",
            [execution_id],
            |row| row.get(0),
        )?;
        if status != "validation_failed" {
            transition(
                "execution",
                Some(status),
                "validation_failed",
                ExecutionStatus::parse,
                ExecutionStatus::permits,
            )?;
        }
        let now = now_ms()?;
        tx.execute(
            "INSERT INTO validation_failure_history(execution_id,evidence,created_at) VALUES (?1,?2,?3)",
            params![execution_id, evidence, now],
        )?;
        tx.execute(
            "INSERT INTO validation_failures(execution_id,evidence,created_at) VALUES (?1,?2,?3) ON CONFLICT(execution_id) DO NOTHING",
            params![execution_id, evidence, now],
        )?;
        tx.execute(
            "UPDATE executions SET status='validation_failed',updated_at=?2 WHERE id=?1",
            params![execution_id, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn has_unresolved_task_execution(&self, task_id: &str) -> Result<bool, StateError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM executions e JOIN task_revisions r ON r.id=e.task_revision_id WHERE r.task_id=?1 AND e.status IN ('running','unknown') AND NOT EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id))",
            [task_id],
            |row| row.get(0),
        )?)
    }

    /// Persist the whole attempt reservation before any side-effecting provider request.
    pub(crate) fn begin_recovery_attempt(
        &mut self,
        context: &RecoveryContext,
        attempt: &str,
        session: &str,
        turn: &str,
        digest: &str,
        mode: &str,
    ) -> Result<(), StateError> {
        let tx = self.connection.transaction()?;
        let current:String=tx.query_row("SELECT status FROM executions WHERE id=?1 AND id NOT IN (SELECT execution_id FROM abandoned_executions)",[&context.execution_id],|r|r.get(0))?;
        if current != context.status
            || !matches!(
                current.as_str(),
                "agent_failed" | "interrupted" | "agent_succeeded" | "validation_failed"
            )
        {
            return Err(StateError::Git(
                "execution is not eligible for explicit continuation".into(),
            ));
        }
        let now = now_ms()?;
        let ordinal: i64 = tx.query_row(
            "SELECT COALESCE(MAX(ordinal),0)+1 FROM attempts WHERE execution_id=?1",
            [&context.execution_id],
            |r| r.get(0),
        )?;
        let mut policy: serde_json::Value = serde_json::from_str(&context.policy_snapshot)
            .map_err(|e| StateError::Git(e.to_string()))?;
        if let Some(obj) = policy.as_object_mut() {
            obj.remove("candidate_sha256");
        }
        tx.execute(
            "UPDATE executions SET status='running',policy_snapshot=?2,updated_at=?3 WHERE id=?1",
            params![context.execution_id, policy.to_string(), now],
        )?;
        tx.execute("INSERT INTO attempts(id,execution_id,ordinal,status,created_at,updated_at) VALUES (?1,?2,?3,'running',?4,?4)",params![attempt,context.execution_id,ordinal,now])?;
        tx.execute("INSERT INTO runtime_sessions(id,execution_id,attempt_id,provider,status,created_at,updated_at) VALUES (?1,?2,?3,'codex-app-server','running',?4,?4)",params![session,context.execution_id,attempt,now])?;
        tx.execute("INSERT INTO provider_turns(id,runtime_session_id,ordinal,status,created_at,updated_at) VALUES (?1,?2,1,'running',?3,?3)",params![turn,session,now])?;
        let evidence=serde_json::json!({"prior_session":context.provider_session_id,"prior_turn":context.provider_turn_id,"reviewed_candidate_sha256":digest,"mode":mode}).to_string();
        tx.execute("INSERT INTO reconciliation_events(id,execution_id,action,provenance,created_at) VALUES (?1,?2,?3,?4,?5)",params![attempt,context.execution_id,mode,evidence.as_bytes(),now])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn abandon(
        &mut self,
        context: &RecoveryContext,
        reason: &str,
    ) -> Result<(), StateError> {
        if reason.trim().is_empty()
            || !matches!(
                context.status.as_str(),
                "agent_failed" | "interrupted" | "agent_succeeded" | "validation_failed"
            )
            || !matches!(
                context.turn_status.as_str(),
                "completed" | "failed" | "interrupted"
            )
        {
            return Err(StateError::Git(
                "abandon requires a known terminal turn and owner reason".into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO abandoned_executions(execution_id,reason,created_at) VALUES (?1,?2,?3)",
            params![context.execution_id, reason, now_ms()?],
        )?;
        Ok(())
    }

    pub fn recovery_context(
        &self,
        execution_id: &str,
    ) -> Result<Option<RecoveryContext>, StateError> {
        let sql=self.abandonment_aware_sql("SELECT e.id,CASE WHEN EXISTS(SELECT 1 FROM abandoned_executions x WHERE x.execution_id=e.id) THEN 'abandoned' ELSE e.status END,p.root_path,w.id,w.path,COALESCE(w.branch,''),COALESCE(e.code_head,''),tr.task_id,tr.id,tr.spec_bytes,e.policy_snapshot,rs.id,rs.provider_session_id,a.id,pt.id,pt.provider_turn_id,rs.status,pt.status FROM executions e JOIN workspaces w ON w.id=e.workspace_id JOIN projects p ON p.id=w.project_id JOIN task_revisions tr ON tr.id=e.task_revision_id JOIN runtime_sessions rs ON rs.execution_id=e.id JOIN attempts a ON a.id=rs.attempt_id JOIN provider_turns pt ON pt.runtime_session_id=rs.id WHERE e.id=?1 ORDER BY a.ordinal DESC,pt.ordinal DESC LIMIT 1")?;
        Ok(self
            .connection
            .query_row(&sql, [execution_id], |row| {
                Ok(RecoveryContext {
                    execution_id: row.get(0)?,
                    status: row.get(1)?,
                    project_root: row.get(2)?,
                    workspace_id: row.get(3)?,
                    workspace_path: row.get(4)?,
                    branch: row.get(5)?,
                    initial_head: row.get(6)?,
                    task_id: row.get(7)?,
                    task_revision_id: row.get(8)?,
                    spec_bytes: row.get(9)?,
                    policy_snapshot: row.get(10)?,
                    runtime_session_id: row.get(11)?,
                    provider_session_id: row.get(12)?,
                    attempt_id: row.get(13)?,
                    provider_turn_record_id: row.get(14)?,
                    provider_turn_id: row.get(15)?,
                    runtime_status: row.get(16)?,
                    turn_status: row.get(17)?,
                })
            })
            .optional()?)
    }

    pub fn task_execution_ids(&self, task_id: &str) -> Result<Vec<String>, StateError> {
        let mut statement = self.connection.prepare(
            "SELECT e.id FROM executions e JOIN task_revisions tr ON tr.id=e.task_revision_id WHERE tr.task_id=?1 ORDER BY e.created_at,e.id",
        )?;
        let rows = statement.query_map([task_id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StateError::from)
    }

    /// Reconcile one exact stored turn from non-model provider history. A completed turn becomes
    /// agent_succeeded only when the caller supplied a digest after explicit candidate review.
    pub fn reconcile_terminal(
        &mut self,
        context: &RecoveryContext,
        provider_status: &str,
        candidate_digest: Option<&str>,
        provenance: &[u8],
    ) -> Result<(), StateError> {
        if !matches!(provider_status, "completed" | "failed" | "interrupted") {
            return Err(StateError::Git(
                "provider history has no recognized terminal status".into(),
            ));
        }
        let tx = self.connection.transaction()?;
        let current: (String, String, String, String, String, String, Option<String>, String) = tx.query_row(
            "SELECT e.status,rs.id,rs.status,a.id,a.status,pt.id,pt.provider_turn_id,pt.status FROM executions e JOIN runtime_sessions rs ON rs.execution_id=e.id JOIN attempts a ON a.id=rs.attempt_id JOIN provider_turns pt ON pt.runtime_session_id=rs.id WHERE e.id=?1 ORDER BY a.ordinal DESC,pt.ordinal DESC LIMIT 1",
            [&context.execution_id],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
        )?;
        let (execution_status, attempt_status) = match provider_status {
            "completed" if candidate_digest.is_some() => ("agent_succeeded", "succeeded"),
            "completed" => ("unknown", "unknown"),
            "failed" => ("agent_failed", "failed"),
            "interrupted" => ("interrupted", "interrupted"),
            _ => unreachable!(),
        };
        let session_status_matches =
            current.2 == "running" || current.2 == "unknown" || current.2 == provider_status;
        let turn_status_matches =
            current.7 == "running" || current.7 == "unknown" || current.7 == provider_status;
        let attempt_status_matches =
            current.4 == "running" || current.4 == "unknown" || current.4 == attempt_status;
        if current.1 != context.runtime_session_id
            || current.3 != context.attempt_id
            || current.5 != context.provider_turn_record_id
            || current.6 != context.provider_turn_id
            || !matches!(current.0.as_str(), "running" | "unknown")
            || !session_status_matches
            || !turn_status_matches
            || !attempt_status_matches
        {
            return Err(StateError::Git(
                "stored execution lineage changed or is not recoverable".into(),
            ));
        }
        let now = now_ms()?;
        tx.execute(
            "UPDATE provider_turns SET status=?2,updated_at=?3 WHERE id=?1",
            params![context.provider_turn_record_id, provider_status, now],
        )?;
        tx.execute(
            "UPDATE runtime_sessions SET status=?2,updated_at=?3 WHERE id=?1",
            params![context.runtime_session_id, provider_status, now],
        )?;
        tx.execute(
            "UPDATE attempts SET status=?2,updated_at=?3 WHERE id=?1",
            params![context.attempt_id, attempt_status, now],
        )?;
        if let Some(digest) = candidate_digest {
            let mut policy: serde_json::Value = serde_json::from_str(&context.policy_snapshot)
                .map_err(|error| StateError::Git(error.to_string()))?;
            policy["candidate_sha256"] = serde_json::json!(digest);
            tx.execute(
                "UPDATE executions SET status=?2,policy_snapshot=?3,updated_at=?4 WHERE id=?1",
                params![
                    context.execution_id,
                    execution_status,
                    policy.to_string(),
                    now
                ],
            )?;
        } else {
            tx.execute(
                "UPDATE executions SET status=?2,updated_at=?3 WHERE id=?1",
                params![context.execution_id, execution_status, now],
            )?;
        }
        tx.execute(
            "INSERT INTO reconciliation_events(id,execution_id,action,provenance,created_at) VALUES (?1,?2,'terminal-history',?3,?4)",
            params![format!("reconcile-{now}"), context.execution_id, provenance, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn record_reconciliation_rejection(
        &mut self,
        execution_id: &str,
        provenance: &[u8],
    ) -> Result<(), StateError> {
        let now = now_ms()?;
        self.connection.execute(
            "INSERT INTO reconciliation_events(id,execution_id,action,provenance,created_at) VALUES (?1,?2,'rejected',?3,?4)",
            params![format!("reconcile-{now}"), execution_id, provenance, now],
        )?;
        Ok(())
    }

    pub fn reconciliation_event_count(&self) -> Result<i64, StateError> {
        Ok(self
            .connection
            .query_row("SELECT count(*) FROM reconciliation_events", [], |row| {
                row.get(0)
            })?)
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LegacyImportSummary {
    pub source_identity: String,
    pub source_sha256: String,
    pub row_digest: String,
    pub runs: i64,
    pub turns: i64,
    pub verified: i64,
    pub orphan_turns: i64,
    pub imported_at: i64,
    pub already_imported: bool,
    pub rows: serde_json::Value,
}

fn import_legacy_rows(
    destination: &mut Connection,
    source: &Path,
) -> Result<LegacyImportSummary, StateError> {
    use rusqlite::{OpenFlags, types::ValueRef};
    let source = source.canonicalize()?;
    let bytes = fs::read(&source)?;
    let source_sha256 = format!("{:x}", Sha256::digest(bytes));
    let source_identity = source.to_string_lossy().into_owned();
    let legacy = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let required = [
        (
            "runs",
            [
                "id",
                "task",
                "worktree",
                "branch",
                "model",
                "effort",
                "mode",
                "started",
                "ended",
                "session",
                "result",
                "exit_code",
                "validation_seconds",
                "head",
                "pr",
            ]
            .as_slice(),
        ),
        (
            "turns",
            [
                "run_id",
                "ordinal",
                "input_tokens",
                "cached_input_tokens",
                "output_tokens",
                "reasoning_output_tokens",
            ]
            .as_slice(),
        ),
        (
            "verified",
            ["task", "head", "worktree", "verified_at"].as_slice(),
        ),
    ];
    for (table, required_columns) in required {
        let mut statement = legacy.prepare(&format!("PRAGMA table_info({table})"))?;
        let names = statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        let expected: std::collections::BTreeSet<&str> = required_columns.iter().copied().collect();
        if names
            .iter()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>()
            != expected
        {
            return Err(StateError::Git(format!(
                "legacy database schema mismatch in {table}; columns differ from the supported task.py schema"
            )));
        }
    }
    fn read_table(
        connection: &Connection,
        table: &str,
    ) -> Result<Vec<serde_json::Value>, StateError> {
        let order = match table {
            "runs" => "id",
            "turns" => "run_id,ordinal",
            "verified" => "task,head",
            _ => return Err(StateError::Git("unexpected legacy table".into())),
        };
        let mut statement =
            connection.prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))?;
        let names: Vec<String> = statement
            .column_names()
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        let mut rows = statement.query([])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let mut value = serde_json::Map::new();
            for (index, name) in names.iter().enumerate() {
                let json = match row.get_ref(index)? {
                    ValueRef::Null => serde_json::Value::Null,
                    ValueRef::Integer(v) => v.into(),
                    ValueRef::Real(v) => serde_json::Number::from_f64(v)
                        .map_or(serde_json::Value::Null, serde_json::Value::Number),
                    ValueRef::Text(v) => String::from_utf8_lossy(v).into_owned().into(),
                    ValueRef::Blob(v) => serde_json::Value::Array(
                        v.iter()
                            .map(|byte| serde_json::Value::from(*byte))
                            .collect(),
                    ),
                };
                value.insert(name.clone(), json);
            }
            result.push(serde_json::Value::Object(value));
        }
        Ok(result)
    }
    let runs = read_table(&legacy, "runs")?;
    let turns = read_table(&legacy, "turns")?;
    let verified = read_table(&legacy, "verified")?;
    let run_ids: std::collections::BTreeSet<i64> = runs
        .iter()
        .filter_map(|row| row.get("id").and_then(serde_json::Value::as_i64))
        .collect();
    let orphan_turns = turns
        .iter()
        .filter(|row| {
            row.get("run_id")
                .and_then(serde_json::Value::as_i64)
                .is_none_or(|id| !run_ids.contains(&id))
        })
        .count() as i64;
    let rows = serde_json::json!({"runs": runs, "turns": turns, "verified": verified});
    let rows_json =
        serde_json::to_string(&rows).map_err(|error| StateError::Git(error.to_string()))?;
    let row_digest = format!("{:x}", Sha256::digest(rows_json.as_bytes()));
    let tx = destination.transaction()?;
    if let Some((existing_hash, existing_digest)) = tx
        .query_row(
            "SELECT source_sha256, row_digest FROM legacy_imports WHERE source_identity=?1",
            [&source_identity],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if existing_hash != source_sha256 || existing_digest != row_digest {
            return Err(StateError::Git(
                "legacy source changed after import; refusing conflicting re-import".into(),
            ));
        }
        let mut summary = tx.query_row("SELECT source_identity, source_sha256, row_digest, runs_count, turns_count, verified_count, orphan_turns, imported_at FROM legacy_imports WHERE source_identity=?1", [&source_identity], |row| Ok(LegacyImportSummary { source_identity: row.get(0)?, source_sha256: row.get(1)?, row_digest: row.get(2)?, runs: row.get(3)?, turns: row.get(4)?, verified: row.get(5)?, orphan_turns: row.get(6)?, imported_at: row.get(7)?, already_imported: true, rows: rows.clone() }))?;
        summary.already_imported = true;
        tx.commit()?;
        return Ok(summary);
    }
    let duplicate: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM legacy_imports WHERE row_digest=?1)",
        [&row_digest],
        |r| r.get(0),
    )?;
    if duplicate {
        return Err(StateError::Git(
            "identical legacy rows already imported from another source; refusing duplicate usage"
                .into(),
        ));
    }
    let imported_at = now_ms()?;
    let summary = LegacyImportSummary {
        source_identity: source_identity.clone(),
        source_sha256: source_sha256.clone(),
        row_digest: row_digest.clone(),
        runs: runs.len() as i64,
        turns: turns.len() as i64,
        verified: verified.len() as i64,
        orphan_turns,
        imported_at,
        already_imported: false,
        rows,
    };
    tx.execute("INSERT INTO legacy_imports(source_identity,source_sha256,row_digest,rows_json,runs_count,turns_count,verified_count,orphan_turns,imported_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)", params![source_identity, source_sha256, row_digest, rows_json, summary.runs, summary.turns, summary.verified, orphan_turns, imported_at])?;
    tx.commit()?;
    Ok(summary)
}

fn transition<T: Copy>(
    entity: &'static str,
    current: Option<String>,
    next_text: &str,
    parse: fn(&str) -> Option<T>,
    permits: fn(T, T) -> bool,
) -> Result<(), StateError> {
    let from = current.ok_or_else(|| StateError::Git(format!("{entity} does not exist")))?;
    let old = parse(&from)
        .ok_or_else(|| StateError::Git(format!("unknown stored {entity} status {from}")))?;
    let next = parse(next_text)
        .ok_or_else(|| StateError::Git(format!("unknown requested {entity} status {next_text}")))?;
    if !permits(old, next) {
        return Err(StateError::InvalidTransition {
            entity,
            from,
            to: next_text.into(),
        });
    }
    Ok(())
}

fn ensure_updated(entity: &'static str, changed: u64) -> Result<(), StateError> {
    if changed == 0 {
        return Err(StateError::Git(format!("{entity} does not exist")));
    }
    Ok(())
}
fn parse_attempt(s: &str) -> Option<AttemptStatus> {
    Some(match s {
        "running" => AttemptStatus::Running,
        "succeeded" => AttemptStatus::Succeeded,
        "failed" => AttemptStatus::Failed,
        "unknown" => AttemptStatus::Unknown,
        "interrupted" => AttemptStatus::Interrupted,
        _ => return None,
    })
}
fn parse_runtime(s: &str) -> Option<RuntimeStatus> {
    Some(match s {
        "running" => RuntimeStatus::Running,
        "completed" => RuntimeStatus::Completed,
        "failed" => RuntimeStatus::Failed,
        "unknown" => RuntimeStatus::Unknown,
        "interrupted" => RuntimeStatus::Interrupted,
        _ => return None,
    })
}

fn transition_row<T: Copy>(
    connection: &mut Connection,
    entity: &'static str,
    table: &'static str,
    id: &str,
    next: &str,
    parse: fn(&str) -> Option<T>,
    permits: fn(T, T) -> bool,
) -> Result<(), StateError> {
    let tx = connection.transaction()?;
    let current: Option<String> = tx
        .query_row(
            &format!("SELECT status FROM {table} WHERE id=?1"),
            [id],
            |r| r.get(0),
        )
        .optional()?;
    transition(entity, current, next, parse, permits)?;
    tx.execute(
        &format!("UPDATE {table} SET status=?2, updated_at=?3 WHERE id=?1"),
        params![id, next, now_ms()?],
    )?;
    tx.commit()?;
    Ok(())
}

fn migrate(connection: &mut Connection) -> Result<(), StateError> {
    let mut version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(StateError::Git(format!(
            "database schema version {version} is newer than supported version {SCHEMA_VERSION}"
        )));
    }
    if version == 0 {
        let tx = connection.transaction()?;
        tx.execute_batch(SCHEMA_V1)?;
        tx.pragma_update(None, "user_version", 1)?;
        tx.commit()?;
        version = 1;
    }
    if version < 2 {
        let tx = connection.transaction()?;
        tx.execute_batch(
            "CREATE TABLE validation_failures(execution_id TEXT PRIMARY KEY REFERENCES executions(id), evidence BLOB NOT NULL, created_at INTEGER NOT NULL);",
        )?;
        tx.pragma_update(None, "user_version", 2)?;
        tx.commit()?;
        version = 2;
    }
    if version < 3 {
        let tx = connection.transaction()?;
        tx.execute_batch(
            "CREATE TABLE reconciliation_events(id TEXT PRIMARY KEY, execution_id TEXT NOT NULL REFERENCES executions(id), action TEXT NOT NULL, provenance BLOB NOT NULL, created_at INTEGER NOT NULL); CREATE INDEX reconciliation_events_execution ON reconciliation_events(execution_id, created_at);",
        )?;
        tx.pragma_update(None, "user_version", 3)?;
        tx.commit()?;
        version = 3;
    }
    if version < 4 {
        let tx = connection.transaction()?;
        tx.execute_batch("CREATE TABLE execution_events(id INTEGER PRIMARY KEY AUTOINCREMENT,execution_id TEXT NOT NULL REFERENCES executions(id),phase TEXT NOT NULL,outcome TEXT NOT NULL,detail TEXT,created_at INTEGER NOT NULL); CREATE INDEX execution_events_execution ON execution_events(execution_id,id);")?;
        tx.pragma_update(None, "user_version", 4)?;
        tx.commit()?;
        version = 4;
    }
    if version < 5 {
        let tx = connection.transaction()?;
        tx.execute_batch("ALTER TABLE execution_events ADD COLUMN attempt_id TEXT; ALTER TABLE execution_events ADD COLUMN runtime_session_id TEXT; ALTER TABLE execution_events ADD COLUMN provider_session_id TEXT; ALTER TABLE execution_events ADD COLUMN provider_turn_id TEXT;")?;
        tx.pragma_update(None, "user_version", 5)?;
        tx.commit()?;
    }
    if version < 6 {
        let tx = connection.transaction()?;
        tx.execute_batch("CREATE TABLE legacy_imports(source_identity TEXT PRIMARY KEY,source_sha256 TEXT NOT NULL,row_digest TEXT NOT NULL,rows_json TEXT NOT NULL,runs_count INTEGER NOT NULL,turns_count INTEGER NOT NULL,verified_count INTEGER NOT NULL,orphan_turns INTEGER NOT NULL,imported_at INTEGER NOT NULL);")?;
        tx.pragma_update(None, "user_version", 6)?;
        tx.commit()?;
    }
    if version < 7 {
        let tx = connection.transaction()?;
        tx.execute_batch("CREATE TABLE historical_evidence(task_id TEXT NOT NULL,code_head TEXT NOT NULL,policy_revision TEXT NOT NULL,evidence TEXT NOT NULL,PRIMARY KEY(task_id,code_head,policy_revision)); CREATE TABLE publication(branch TEXT PRIMARY KEY,head TEXT NOT NULL,status TEXT NOT NULL,detail TEXT); CREATE TABLE commit_intents(execution_id TEXT PRIMARY KEY REFERENCES executions(id),parent TEXT NOT NULL,tree TEXT NOT NULL); CREATE TABLE validation_failure_history(id INTEGER PRIMARY KEY AUTOINCREMENT,execution_id TEXT NOT NULL REFERENCES executions(id),evidence BLOB NOT NULL,created_at INTEGER NOT NULL);")?;
        tx.pragma_update(None, "user_version", 7)?;
        tx.commit()?;
    }
    if version < 8 {
        let tx = connection.transaction()?;
        tx.execute_batch("ALTER TABLE commit_intents ADD COLUMN evidence TEXT; CREATE TABLE abandoned_executions(execution_id TEXT PRIMARY KEY REFERENCES executions(id),reason TEXT NOT NULL,created_at INTEGER NOT NULL);")?;
        tx.pragma_update(None, "user_version", 8)?;
        tx.commit()?;
    }
    if version < 9 {
        let tx = connection.transaction()?;
        tx.execute_batch(include_str!("../migrations/009_supervision.sql"))?;
        tx.pragma_update(None, "user_version", 9)?;
        tx.commit()?;
    }
    Ok(())
}

const SCHEMA_V1: &str = r#"
CREATE TABLE projects(id TEXT PRIMARY KEY, root_path TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE workspaces(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), path TEXT NOT NULL, branch TEXT, base_commit TEXT, created_at INTEGER NOT NULL);
CREATE TABLE task_revisions(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), task_id TEXT NOT NULL, revision TEXT NOT NULL, spec_bytes BLOB NOT NULL, policy_revision TEXT NOT NULL, created_at INTEGER NOT NULL, UNIQUE(project_id, task_id, revision));
CREATE TABLE executions(id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspaces(id), task_revision_id TEXT NOT NULL REFERENCES task_revisions(id), status TEXT NOT NULL CHECK(status IN ('queued','running','agent_succeeded','agent_failed','unknown','interrupted','validated','validation_failed')), effective_model TEXT NOT NULL, effective_effort TEXT NOT NULL, policy_snapshot TEXT NOT NULL, code_head TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE attempts(id TEXT PRIMARY KEY, execution_id TEXT NOT NULL REFERENCES executions(id), ordinal INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('running','succeeded','failed','unknown','interrupted')), created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, UNIQUE(execution_id, ordinal));
CREATE TABLE runtime_sessions(id TEXT PRIMARY KEY, execution_id TEXT NOT NULL REFERENCES executions(id), attempt_id TEXT NOT NULL REFERENCES attempts(id), provider TEXT NOT NULL, provider_session_id TEXT, status TEXT NOT NULL CHECK(status IN ('running','completed','failed','unknown','interrupted')), created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE provider_turns(id TEXT PRIMARY KEY, runtime_session_id TEXT NOT NULL REFERENCES runtime_sessions(id), ordinal INTEGER NOT NULL, provider_turn_id TEXT, status TEXT NOT NULL CHECK(status IN ('running','completed','failed','unknown','interrupted')), last_input_tokens INTEGER, last_cached_input_tokens INTEGER, last_output_tokens INTEGER, last_reasoning_tokens INTEGER, last_total_tokens INTEGER, cumulative_input_tokens INTEGER, cumulative_cached_input_tokens INTEGER, cumulative_output_tokens INTEGER, cumulative_reasoning_tokens INTEGER, cumulative_total_tokens INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, UNIQUE(runtime_session_id, ordinal));
CREATE TABLE validation_evidence(id TEXT PRIMARY KEY, execution_id TEXT NOT NULL REFERENCES executions(id), task_revision_id TEXT NOT NULL REFERENCES task_revisions(id), policy_revision TEXT NOT NULL, code_head TEXT NOT NULL, command TEXT NOT NULL, exit_code INTEGER, evidence BLOB NOT NULL, created_at INTEGER NOT NULL);
"#;

fn git_common_dir(repository: &Path) -> Result<PathBuf, StateError> {
    let output = Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(repository)
        .output()
        .map_err(StateError::Io)?;
    if !output.status.success() {
        return Err(StateError::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let path = PathBuf::from(raw);
    let absolute = if path.is_absolute() {
        path
    } else {
        repository.join(path)
    };
    Ok(absolute.canonicalize()?)
}

fn now_ms() -> Result<i64, StateError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| StateError::Git(e.to_string()))?
        .as_millis();
    i64::try_from(millis).map_err(|e| StateError::Git(e.to_string()))
}

fn redact_and_bound(input: &str) -> String {
    let mut output = String::new();
    for (index, line) in input.lines().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        let lower = line.to_ascii_lowercase();
        if [
            "authorization",
            "api_key",
            "apikey",
            "access_token",
            "refresh_token",
            "password",
            "secret",
        ]
        .iter()
        .any(|key| lower.contains(key))
        {
            output.push_str("[REDACTED]");
        } else {
            output.push_str(line);
        }
        if output.len() >= MAX_LOG_DETAIL_BYTES {
            let marker = "...[truncated]";
            let mut end = MAX_LOG_DETAIL_BYTES - marker.len();
            while !output.is_char_boundary(end) {
                end -= 1;
            }
            output.truncate(end);
            output.push_str(marker);
            break;
        }
    }
    output
}

pub struct RepositoryLock {
    file: File,
}
impl RepositoryLock {
    fn try_acquire(path: &Path) -> Result<Self, StateError> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: flock operates on a live descriptor owned by `file`; it is released on close.
            let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if result == 0 {
                return Ok(Self { file });
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock {
                return Err(StateError::Git(
                    "Another task is running in this repository; parallel runs are disabled."
                        .into(),
                ));
            }
            Err(StateError::Io(error))
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Err(StateError::UnsupportedPlatform)
        }
    }
}
impl Drop for RepositoryLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: descriptor remains live until this `File` is dropped.
            let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Child, Stdio},
        sync::atomic::{AtomicU64, Ordering},
        thread,
        time::Duration,
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        state: RepositoryState,
    }
    impl Fixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "orchestrator-state-{}-{unique}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            let status = Command::new("git")
                .args(["init", "-q", "--initial-branch=main"])
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success());
            let commit = Command::new("git")
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "fixture",
                ])
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(commit.success());
            let state = RepositoryState::open(&root).unwrap();
            Self { root, state }
        }
        fn record_chain(&mut self) {
            self.state
                .create_project("project-1", self.root.to_str().unwrap())
                .unwrap();
            self.state
                .create_workspace(
                    "workspace-1",
                    "project-1",
                    self.root.to_str().unwrap(),
                    Some("main"),
                    None,
                )
                .unwrap();
            self.state
                .create_task_revision(
                    "revision-1",
                    "project-1",
                    "B1-0002",
                    "abc123",
                    b"---\n{}\n---\n",
                    "policy-7",
                )
                .unwrap();
            self.state
                .create_execution(ExecutionRecord {
                    id: "execution-1",
                    workspace_id: "workspace-1",
                    task_revision_id: "revision-1",
                    model: "gpt-6-luna",
                    effort: "high",
                    policy: "{\"network\":false}",
                    code_head: Some("deadbeef"),
                })
                .unwrap();
            self.state
                .create_attempt("attempt-1", "execution-1", 1)
                .unwrap();
            self.state
                .create_runtime_session("session-1", "execution-1", "attempt-1", "codex")
                .unwrap();
            self.state
                .set_runtime_session_id("session-1", "provider-session-real-id")
                .unwrap();
            self.state
                .create_provider_turn("turn-1", "session-1", 1, Some("provider-turn-real-id"))
                .unwrap();
        }
    }

    #[test]
    fn read_only_open_does_not_create_state_for_empty_repository() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "orchestrator-readonly-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        assert!(RepositoryState::open_read_only(&root).unwrap().is_none());
        assert!(!root.join(".git/orchestrator-task-state").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bounded_event_history_redacts_secrets_and_summaries_keep_missing_usage_null() {
        let mut fixture = Fixture::new();
        fixture.record_chain();
        let truncated = redact_and_bound(&"é".repeat(MAX_LOG_DETAIL_BYTES));
        assert!(truncated.ends_with("...[truncated]"));
        assert!(truncated.len() <= MAX_LOG_DETAIL_BYTES);
        for index in 0..(MAX_LOG_EVENTS + 2) {
            fixture
                .state
                .record_event(
                    "execution-1",
                    "runtime",
                    "progress",
                    Some("Authorization: Bearer abc"),
                )
                .unwrap();
            if index == 0 {
                fixture
                    .state
                    .record_event("execution-1", "runtime", "ok", Some("safe detail"))
                    .unwrap();
            }
        }
        let logs = fixture
            .state
            .recent_events(Some("execution-1"), None, MAX_LOG_EVENTS)
            .unwrap();
        assert_eq!(logs.len() as i64, MAX_LOG_EVENTS);
        assert!(
            logs.iter()
                .all(|event| event.detail.as_deref() != Some("Authorization: Bearer abc"))
        );
        assert!(
            logs.iter()
                .any(|event| event.detail.as_deref() == Some("[REDACTED]"))
        );
        let rows = fixture.state.execution_summaries(Some("B1-0002")).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].input_tokens, None);
        assert_eq!(rows[0].total_tokens, None);
        assert_eq!(rows[0].human_acceptance, None);
    }

    #[test]
    fn cumulative_usage_deduplicates_resumed_provider_threads_and_refuses_partial_totals() {
        let mut fixture = Fixture::new();
        fixture.record_chain();
        let state = &mut fixture.state;
        let snapshot = |input| UsageSnapshot {
            input_tokens: Some(input),
            cached_input_tokens: Some(input / 2),
            output_tokens: Some(2),
            reasoning_tokens: Some(0),
            total_tokens: Some(input + 2),
        };
        state
            .record_turn_usage("turn-1", &snapshot(100), &snapshot(100))
            .unwrap();
        state.create_attempt("attempt-2", "execution-1", 2).unwrap();
        state
            .create_runtime_session("session-2", "execution-1", "attempt-2", "codex")
            .unwrap();
        state
            .set_runtime_session_id("session-2", "provider-session-real-id")
            .unwrap();
        state
            .create_provider_turn("turn-2", "session-2", 1, Some("provider-turn-next"))
            .unwrap();
        state
            .record_turn_usage("turn-2", &snapshot(50), &snapshot(150))
            .unwrap();
        let rows = state.execution_summaries(None).unwrap();
        assert_eq!(rows[0].input_tokens, Some(150));
        assert_eq!(rows[0].usage_completeness, "complete");
        state.create_attempt("attempt-3", "execution-1", 3).unwrap();
        state
            .create_runtime_session("session-3", "execution-1", "attempt-3", "codex")
            .unwrap();
        state
            .set_runtime_session_id("session-3", "different-provider-thread")
            .unwrap();
        state
            .create_provider_turn("turn-3", "session-3", 1, None)
            .unwrap();
        let rows = state.execution_summaries(None).unwrap();
        assert_eq!(rows[0].input_tokens, None);
        assert_eq!(rows[0].usage_completeness, "partial");
    }

    #[test]
    fn linked_records_survive_reopen_and_usage_is_nullable_and_separate() {
        let mut fixture = Fixture::new();
        fixture.record_chain();
        fixture
            .state
            .record_turn_usage(
                "turn-1",
                &UsageSnapshot {
                    input_tokens: Some(11),
                    total_tokens: Some(13),
                    ..Default::default()
                },
                &UsageSnapshot {
                    input_tokens: Some(21),
                    total_tokens: Some(23),
                    ..Default::default()
                },
            )
            .unwrap();
        fixture
            .state
            .record_turn_usage(
                "turn-1",
                &UsageSnapshot {
                    input_tokens: Some(9),
                    ..Default::default()
                },
                &UsageSnapshot {
                    input_tokens: Some(19),
                    total_tokens: Some(20),
                    ..Default::default()
                },
            )
            .unwrap();
        fixture
            .state
            .transition_execution("execution-1", ExecutionStatus::Running)
            .unwrap();
        fixture
            .state
            .transition_execution("execution-1", ExecutionStatus::AgentSucceeded)
            .unwrap();
        fixture
            .state
            .record_validation(ValidationRecord {
                id: "validation-1",
                execution_id: "execution-1",
                task_revision_id: "revision-1",
                policy_revision: "policy-7",
                code_head: "deadbeef",
                command: "cargo test",
                exit_code: Some(0),
                evidence: b"ok",
            })
            .unwrap();
        assert_eq!(
            fixture.state.execution_status("execution-1").unwrap(),
            Some(ExecutionStatus::Validated)
        );
        let db_path = fixture.state.paths().database.clone();
        drop(fixture.state);
        let reopened = RepositoryState::open(&fixture.root).unwrap();
        assert_eq!(reopened.count("provider_turns").unwrap(), 1);
        let conn = Connection::open(db_path).unwrap();
        let usage: (Option<i64>, Option<i64>, Option<i64>) = conn.query_row("SELECT last_input_tokens,cumulative_input_tokens,last_output_tokens FROM provider_turns WHERE id='turn-1'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(usage, (Some(9), Some(21), None));
    }

    #[test]
    fn foreign_keys_reject_orphan_records_and_failed_insert_is_atomic() {
        let fixture = Fixture::new();
        assert!(fixture.state.connection.execute("INSERT INTO workspaces(id,project_id,path,created_at) VALUES ('orphan','absent','/tmp',1)", []).is_err());
        assert_eq!(fixture.state.count("workspaces").unwrap(), 0);
    }

    #[test]
    fn status_transitions_keep_unknown_interrupted_and_validation_distinct() {
        let mut fixture = Fixture::new();
        fixture.record_chain();
        fixture
            .state
            .create_execution(ExecutionRecord {
                id: "execution-2",
                workspace_id: "workspace-1",
                task_revision_id: "revision-1",
                model: "model",
                effort: "high",
                policy: "{}",
                code_head: None,
            })
            .unwrap();
        fixture
            .state
            .transition_execution("execution-2", ExecutionStatus::Running)
            .unwrap();
        fixture
            .state
            .transition_execution("execution-2", ExecutionStatus::AgentSucceeded)
            .unwrap();
        assert!(matches!(
            fixture
                .state
                .transition_execution("execution-2", ExecutionStatus::Validated),
            Err(StateError::InvalidTransition { .. })
        ));
        fixture
            .state
            .transition_execution("execution-1", ExecutionStatus::Running)
            .unwrap();
        fixture
            .state
            .transition_execution("execution-1", ExecutionStatus::Unknown)
            .unwrap();
        assert!(matches!(
            fixture
                .state
                .transition_execution("execution-1", ExecutionStatus::Validated),
            Err(StateError::InvalidTransition { .. })
        ));
        assert_eq!(
            fixture.state.execution_status("execution-1").unwrap(),
            Some(ExecutionStatus::Unknown)
        );
        assert_eq!(ExecutionStatus::Interrupted.as_str(), "interrupted");
    }

    #[test]
    fn validation_evidence_and_execution_transition_rollback_together() {
        let mut fixture = Fixture::new();
        fixture.record_chain();
        fixture
            .state
            .transition_execution("execution-1", ExecutionStatus::Running)
            .unwrap();
        fixture
            .state
            .create_task_revision(
                "revision-2",
                "project-1",
                "B1-0002",
                "different",
                b"new revision",
                "policy-8",
            )
            .unwrap();
        assert!(
            fixture
                .state
                .record_validation(ValidationRecord {
                    id: "mismatched",
                    execution_id: "execution-1",
                    task_revision_id: "revision-2",
                    policy_revision: "policy-8",
                    code_head: "head",
                    command: "validate",
                    exit_code: Some(0),
                    evidence: b"ok",
                })
                .is_err()
        );
        assert!(
            fixture
                .state
                .record_validation(ValidationRecord {
                    id: "failed-validation",
                    execution_id: "execution-1",
                    task_revision_id: "revision-1",
                    policy_revision: "policy-7",
                    code_head: "head",
                    command: "validate",
                    exit_code: Some(1),
                    evidence: b"failure",
                })
                .is_err()
        );
        assert_eq!(fixture.state.count("validation_evidence").unwrap(), 0);
        assert_eq!(
            fixture.state.execution_status("execution-1").unwrap(),
            Some(ExecutionStatus::Running)
        );
    }

    #[test]
    fn reconciliation_binds_terminal_history_and_requires_candidate_review_for_success() {
        let mut fixture = Fixture::new();
        fixture.record_chain();
        fixture
            .state
            .transition_execution("execution-1", ExecutionStatus::Running)
            .unwrap();
        let context = fixture
            .state
            .recovery_context("execution-1")
            .unwrap()
            .unwrap();
        assert_eq!(
            context.provider_session_id.as_deref(),
            Some("provider-session-real-id")
        );
        assert_eq!(
            context.provider_turn_id.as_deref(),
            Some("provider-turn-real-id")
        );
        fixture
            .state
            .reconcile_terminal(&context, "completed", None, b"provider-history")
            .unwrap();
        assert_eq!(
            fixture.state.execution_status("execution-1").unwrap(),
            Some(ExecutionStatus::Unknown)
        );
        assert_eq!(fixture.state.reconciliation_event_count().unwrap(), 1);

        let mut reviewed = Fixture::new();
        reviewed.record_chain();
        reviewed
            .state
            .transition_execution("execution-1", ExecutionStatus::Running)
            .unwrap();
        let context = reviewed
            .state
            .recovery_context("execution-1")
            .unwrap()
            .unwrap();
        reviewed
            .state
            .reconcile_terminal(
                &context,
                "completed",
                Some("candidate-sha"),
                b"reviewed-provider-history",
            )
            .unwrap();
        assert_eq!(
            reviewed.state.execution_status("execution-1").unwrap(),
            Some(ExecutionStatus::AgentSucceeded)
        );
        assert_eq!(reviewed.state.reconciliation_event_count().unwrap(), 1);
    }

    #[test]
    fn migration_is_idempotent_rolls_back_and_rejects_newer_versions() {
        let fixture = Fixture::new();
        let db = fixture.state.paths().database.clone();
        drop(fixture.state);
        let mut connection = Connection::open(&db).unwrap();
        migrate(&mut connection).unwrap();
        migrate(&mut connection).unwrap();
        connection
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert!(
            migrate(&mut connection)
                .unwrap_err()
                .to_string()
                .contains("newer")
        );

        let broken = fixture.root.join("broken.sqlite3");
        let mut connection = Connection::open(broken).unwrap();
        connection
            .execute_batch("CREATE TABLE executions(id TEXT);")
            .unwrap();
        assert!(migrate(&mut connection).is_err());
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        let leftovers: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('projects','workspaces','task_revisions')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((version, leftovers), (0, 0));
    }

    #[cfg(unix)]
    #[test]
    fn linked_worktrees_share_database_and_python_flock_excludes_rust() {
        let fixture = Fixture::new();
        let second = fixture.root.with_file_name(format!(
            "{}-linked",
            fixture.root.file_name().unwrap().to_string_lossy()
        ));
        let output = Command::new("git")
            .args(["worktree", "add", "--detach", "-q"])
            .arg(&second)
            .current_dir(&fixture.root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let linked = RepositoryState::open(&second).unwrap();
        assert_eq!(fixture.state.paths().database, linked.paths().database);

        let script = "import fcntl,sys,time; f=open(sys.argv[1],'a'); fcntl.flock(f,fcntl.LOCK_EX|fcntl.LOCK_NB); print('ready',flush=True); time.sleep(2)";
        let mut child = Command::new("python3")
            .args(["-c", script])
            .arg(&fixture.state.paths().lock)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        wait_ready(&mut child);
        assert!(matches!(linked.try_lock(), Err(StateError::Git(_))));
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_dir_all(&second).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn lock_is_held_until_guard_drop_and_lock_file_is_preserved() {
        let fixture = Fixture::new();
        let first = fixture.state.try_lock().unwrap();
        assert!(fixture.state.try_lock().is_err());
        drop(first);
        assert!(fixture.state.try_lock().is_ok());
        assert!(fixture.state.paths().lock.exists());
    }

    #[cfg(unix)]
    fn wait_ready(child: &mut Child) {
        use std::io::BufRead;
        let mut output = io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ready");
        thread::sleep(Duration::from_millis(50));
    }
}
