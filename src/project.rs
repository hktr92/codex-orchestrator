//! Read-only project configuration and canonical EPS task discovery.
use crate::repositories::{Checkout, Repositories, Scope};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub schema_version: u32,
    pub repositories: Option<Repositories>,
    pub tasks_dir: String,
    pub base_branch: String,
    pub remote: String,
    pub workspace: WorkspaceConfig,
    pub defaults: DefaultsConfig,
    pub policy: PolicyConfig,
    pub commands: CommandsConfig,
    pub runtime: RuntimeConfig,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceConfig {
    pub strategy: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultsConfig {
    pub model: String,
    pub effort: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyConfig {
    pub network: bool,
    pub approval_mode: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandsConfig {
    #[serde(default)]
    pub validation_inputs: Vec<String>,
    pub preflight: Vec<Vec<String>>,
    pub validation: Vec<Vec<String>>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    pub startup_timeout_seconds: u64,
    pub request_timeout_seconds: u64,
    pub shutdown_timeout_seconds: u64,
    #[serde(default = "default_command_timeout")]
    pub command_timeout_seconds: u64,
    #[serde(default = "default_idle_timeout")]
    pub turn_idle_timeout_seconds: u64,
    #[serde(default = "default_turn_timeout")]
    pub turn_timeout_seconds: u64,
}

fn default_command_timeout() -> u64 {
    900
}
fn default_idle_timeout() -> u64 {
    600
}
fn default_turn_timeout() -> u64 {
    7200
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskMetadata {
    pub id: String,
    pub batch: Option<String>,
    #[serde(default, deserialize_with = "declared_targets")]
    pub targets: Option<Vec<String>>,
    #[serde(default)]
    pub context: Vec<String>,
    #[serde(default)]
    pub acceptance: Vec<AcceptanceCheck>,
    pub codex: TaskCodex,
    pub depends_on: Vec<String>,
    pub preflight: Vec<Vec<String>>,
    pub validation: Vec<Vec<String>>,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcceptanceCheck {
    pub criterion: String,
    #[serde(default, deserialize_with = "expected_stdout")]
    pub expected_stdout: Option<String>,
    #[serde(default, deserialize_with = "unique_map")]
    pub oracles: BTreeMap<String, String>,
    pub command: Vec<String>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCodex {
    pub model: Option<String>,
    pub effort: Option<String>,
}
#[derive(Clone, Debug)]
pub struct TaskSpec {
    pub metadata: TaskMetadata,
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub sha256: String,
}
#[derive(Clone, Debug)]
pub struct Project {
    pub inventory: Option<BTreeMap<String, Checkout>>,
    pub root: PathBuf,
    pub config: ProjectConfig,
    pub tasks: Vec<TaskSpec>,
}
#[derive(Clone, Debug)]
pub struct EffectiveTask {
    pub model: String,
    pub effort: String,
    pub network: bool,
    pub approval_mode: String,
    pub preflight: Vec<Vec<String>>,
    pub validation: Vec<Vec<String>>,
}

fn invalid(message: impl Into<String>) -> String {
    message.into()
}
pub(crate) fn valid_effort(s: &str) -> bool {
    matches!(
        s,
        "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    )
}
fn validate_commands(commands: &[Vec<String>], name: &str) -> Result<(), String> {
    for (i, argv) in commands.iter().enumerate() {
        if argv.is_empty() || argv.iter().any(|arg| arg.trim().is_empty()) {
            return Err(invalid(format!(
                "{name}[{i}] must be a nonempty argv array"
            )));
        }
    }
    Ok(())
}
fn safe_relative_path(s: &str) -> bool {
    let p = Path::new(s);
    !s.is_empty()
        && s.split('/').all(|part| !part.is_empty() && part != ".")
        && !p.is_absolute()
        && p.components().all(|c| matches!(c, Component::Normal(_)))
}
impl ProjectConfig {
    pub fn require_single_repository(root: &Path) -> Result<(), String> {
        Self::read(root, false).map(|_| ())
    }
    fn read(root: &Path, inspection: bool) -> Result<Self, String> {
        let config_path = root.join("orchestrator.toml");
        let text =
            fs::read_to_string(&config_path).map_err(|e| format!("read orchestrator.toml: {e}"))?;
        let config = Self::parse(&text)?;
        if config.repositories.is_some() && !inspection {
            return Err("multi-repository projects are inspection-only until isolated execution is available; use project show or tasks show".into());
        }
        Ok(config)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self =
            toml::from_str(text).map_err(|e| format!("invalid orchestrator.toml: {e}"))?;
        c.validate()?;
        Ok(c)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(invalid(format!(
                "unsupported schema_version {}; supported version is 1",
                self.schema_version
            )));
        }
        if !safe_relative_path(&self.tasks_dir) {
            return Err(invalid("tasks_dir must be a safe repository-relative path"));
        }
        if self.base_branch.trim().is_empty() || self.remote.trim().is_empty() {
            return Err(invalid("base_branch and remote must be nonempty"));
        }
        if self.workspace.strategy != "batch-worktree"
            && self.workspace.strategy != "existing-checkout"
        {
            return Err(invalid(
                "workspace.strategy must be batch-worktree or existing-checkout",
            ));
        }
        if self.defaults.model.trim().is_empty() || !valid_effort(&self.defaults.effort) {
            return Err(invalid("invalid default model or effort"));
        }
        if self.policy.approval_mode != "on-request" && self.policy.approval_mode != "never" {
            return Err(invalid("policy.approval_mode must be on-request or never"));
        }
        let mut inputs = BTreeSet::new();
        for path in &self.commands.validation_inputs {
            if !safe_relative_path(path)
                || path.split('/').any(|p| p == ".git")
                || !inputs.insert(path)
            {
                return Err(format!("invalid or duplicate validation input {path:?}"));
            }
        }
        validate_commands(&self.commands.preflight, "commands.preflight")?;
        validate_commands(&self.commands.validation, "commands.validation")?;
        if self.runtime.startup_timeout_seconds == 0
            || self.runtime.request_timeout_seconds == 0
            || self.runtime.shutdown_timeout_seconds == 0
            || self.runtime.startup_timeout_seconds > 300
            || self.runtime.request_timeout_seconds > 3600
            || self.runtime.shutdown_timeout_seconds > 60
            || !(1..=86400).contains(&self.runtime.command_timeout_seconds)
            || !(1..=86400).contains(&self.runtime.turn_idle_timeout_seconds)
            || !(1..=86400).contains(&self.runtime.turn_timeout_seconds)
            || self.runtime.turn_idle_timeout_seconds > self.runtime.turn_timeout_seconds
        {
            return Err(invalid(
                "runtime timeouts must be positive and within bounds (startup 300, RPC 3600, shutdown 60, command/turn 86400 seconds; idle <= turn)",
            ));
        }
        Ok(())
    }
}
impl Project {
    pub fn load(root: impl AsRef<Path>) -> Result<Self, String> {
        Self::read(root.as_ref(), false)
    }
    /// Only inventory and specification inspection may read a multi-repository project.
    pub fn inspect(root: impl AsRef<Path>) -> Result<Self, String> {
        Self::read(root.as_ref(), true)
    }
    fn read(root: &Path, inspection: bool) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("invalid project root: {e}"))?;
        if !root.is_dir() {
            return Err("project root must be a directory".into());
        }
        let config = ProjectConfig::read(&root, inspection)?;
        let inventory = config
            .repositories
            .as_ref()
            .map(|repos| repos.discover(&root))
            .transpose()?;
        let tasks_path = root
            .join(&config.tasks_dir)
            .canonicalize()
            .map_err(|e| format!("resolve tasks directory: {e}"))?;
        if !tasks_path.starts_with(&root) || !tasks_path.is_dir() {
            return Err("tasks_dir resolves outside project root or is not a directory".into());
        }
        let mut paths: Vec<_> = fs::read_dir(&tasks_path)
            .map_err(|e| format!("read tasks directory: {e}"))?
            .map(|e| e.map(|e| e.path()).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        paths.sort();
        let mut tasks = Vec::new();
        for path in paths {
            if !path.is_file()
                || path.extension().and_then(|e| e.to_str()) != Some("md")
                || path.file_name().and_then(|n| n.to_str()) == Some("README.md")
            {
                continue;
            }
            let canonical_task = path
                .canonicalize()
                .map_err(|e| format!("resolve task file: {e}"))?;
            if !canonical_task.starts_with(&tasks_path) {
                return Err(format!(
                    "task file {} resolves outside tasks directory",
                    path.display()
                ));
            }
            let path = canonical_task;
            let bytes =
                fs::read(&path).map_err(|e| format!("read task {}: {e}", path.display()))?;
            let metadata = parse_task(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            Scope::resolve(&metadata, inventory.as_ref())?;
            let filename = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if filename != metadata.id
                && !filename
                    .strip_prefix(&metadata.id)
                    .is_some_and(|suffix| suffix.starts_with('-') && suffix.len() > 1)
            {
                return Err(format!(
                    "{} filename does not match task id {}",
                    path.display(),
                    metadata.id
                ));
            }
            tasks.push(TaskSpec {
                metadata,
                path,
                sha256: format!("{:x}", Sha256::digest(&bytes)),
                bytes,
            });
        }
        let mut ids = BTreeSet::new();
        for task in &tasks {
            if !ids.insert(task.metadata.id.clone()) {
                return Err(format!("duplicate task id {}", task.metadata.id));
            }
        }
        for task in &tasks {
            for dep in &task.metadata.depends_on {
                if dep == &task.metadata.id {
                    return Err(format!("{} depends on itself", dep));
                }
                if !ids.contains(dep) {
                    return Err(format!(
                        "{} has unknown dependency {}",
                        task.metadata.id, dep
                    ));
                }
            }
        }
        tasks.sort_by(|a, b| a.metadata.id.cmp(&b.metadata.id));
        crate::scheduler::TaskGraph::from_tasks(&tasks)?;
        Ok(Self {
            root,
            config,
            inventory,
            tasks,
        })
    }
    pub fn effective(
        &self,
        task: &TaskSpec,
        model_override: Option<&str>,
        effort_override: Option<&str>,
    ) -> Result<EffectiveTask, String> {
        task.metadata.verify_oracles(&self.root)?;
        let model = model_override
            .or(task.metadata.codex.model.as_deref())
            .unwrap_or(&self.config.defaults.model)
            .to_owned();
        let effort = effort_override
            .or(task.metadata.codex.effort.as_deref())
            .unwrap_or(&self.config.defaults.effort)
            .to_owned();
        if model.trim().is_empty() || !valid_effort(&effort) {
            return Err("invalid explicit model or effort override".into());
        }
        Ok(EffectiveTask {
            model,
            effort,
            network: self.config.policy.network,
            approval_mode: self.config.policy.approval_mode.clone(),
            preflight: self
                .config
                .commands
                .preflight
                .iter()
                .chain(&task.metadata.preflight)
                .cloned()
                .collect(),
            validation: self
                .config
                .commands
                .validation
                .iter()
                .chain(&task.metadata.validation)
                .chain(task.metadata.acceptance.iter().map(|check| &check.command))
                .cloned()
                .collect(),
        })
    }
}
// Explicit null must not be interpreted as implicit authorization of root.
fn expected_stdout<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
fn declared_targets<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Vec::<String>::deserialize(d).map(Some)
}
pub fn parse_task(bytes: &[u8]) -> Result<TaskMetadata, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "task must be UTF-8".to_owned())?;
    let mut lines = text.split_inclusive('\n');
    if lines.next() != Some("---\n") {
        return Err("expected EPS frontmatter opening delimiter".into());
    }
    let mut frontmatter = String::new();
    let mut closed = false;
    for line in lines {
        if line == "---\n" || line == "---" {
            closed = true;
            break;
        }
        frontmatter.push_str(line);
    }
    if !closed {
        return Err("unterminated EPS frontmatter".into());
    }
    let m: TaskMetadata = serde_json::from_str(&frontmatter)
        .map_err(|e| format!("malformed EPS JSON metadata: {e}"))?;
    if let Some(batch) = &m.batch
        && (!valid_slug(batch) || batch.len() > 64)
    {
        return Err(format!("invalid batch {batch:?}"));
    }
    if !valid_task_id(&m.id) {
        return Err(format!("invalid task id {}", m.id));
    }
    if m.codex
        .model
        .as_deref()
        .is_some_and(|model| model.trim().is_empty())
        || m.codex
            .effort
            .as_deref()
            .is_some_and(|effort| !valid_effort(effort))
    {
        return Err("invalid task model or effort".into());
    }
    validate_commands(&m.preflight, "preflight")?;
    if m.validation.is_empty() {
        return Err("validation must contain at least one command".into());
    }
    validate_commands(&m.validation, "validation")?;
    let mut criteria = BTreeSet::new();
    for check in &m.acceptance {
        let name = check.criterion.trim();
        if name.is_empty() || !criteria.insert(name) {
            return Err(format!("empty or duplicate acceptance criterion {name:?}"));
        }
        validate_commands(std::slice::from_ref(&check.command), "acceptance")?;
        if let Some(value) = &check.expected_stdout
            && (value.trim().is_empty()
                || value.len() >= crate::preflight::MAX_OUTPUT_BYTES
                || value.contains('\u{fffd}'))
        {
            return Err(format!("invalid expected_stdout for {name}"));
        }
        for (path, digest) in &check.oracles {
            if !safe_relative_path(path)
                || path.split('/').any(|p| p == ".git")
                || digest.len() != 64
                || !digest
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            {
                return Err(format!("invalid oracle pin {path:?} for {name}"));
            }
        }
    }
    let mut deps = BTreeSet::new();
    for dep in &m.depends_on {
        if !valid_task_id(dep) {
            return Err(format!("invalid dependency id {dep}"));
        }
        if !deps.insert(dep) {
            return Err(format!("duplicate dependency {dep}"));
        }
    }
    Ok(m)
}
fn valid_slug(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase())
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

fn valid_task_id(s: &str) -> bool {
    s.len() <= 64
        && s.rsplit_once('-').is_some_and(|(key, n)| {
            valid_slug(key) && n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit())
        })
}

impl TaskMetadata {
    pub fn verify_oracles(&self, root: &Path) -> Result<(), String> {
        for check in &self.acceptance {
            for (path, pin) in &check.oracles {
                let file = root.join(path);
                if !file.is_file() || file.canonicalize().map_err(|e| e.to_string())? != file {
                    return Err(format!("missing or symlinked oracle {path}"));
                }
                let mut digest = Sha256::new();
                std::io::copy(
                    &mut fs::File::open(&file).map_err(|e| e.to_string())?,
                    &mut digest,
                )
                .map_err(|e| e.to_string())?;
                if format!("{:x}", digest.finalize()) != *pin {
                    return Err(format!("oracle changed: {path}"));
                }
            }
        }
        Ok(())
    }
    /// Preserve numbered B batches. Other namespaces default to a fresh branch per task.
    pub fn batch_key(&self) -> &str {
        if let Some(key) = &self.batch {
            return key;
        }
        if let Some((prefix, _)) = self.id.rsplit_once('-')
            && prefix
                .strip_prefix('B')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            return prefix;
        }
        &self.id
    }
}

/// Repeated keys must not silently replace pins or grants in an owner document.
pub(crate) fn unique_map<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Unique<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("object with distinct keys")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut a: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = a.next_entry()? {
                if out.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate owner key"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn root() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!(
            "orchestrator-project-{}-{unique}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(p.join("tasks")).unwrap();
        p
    }
    fn config(tasks_dir: &str) -> String {
        format!(
            r#"schema_version=1
tasks_dir="{tasks_dir}"
base_branch="main"
remote="origin"
[workspace]
strategy="batch-worktree"
[defaults]
model="gpt-6-luna"
effort="medium"
[policy]
network=false
approval_mode="never"
[commands]
preflight=[["printf","project-preflight"]]
validation=[["printf","project-validation"]]
[runtime]
startup_timeout_seconds=10
request_timeout_seconds=30
shutdown_timeout_seconds=3
"#
        )
    }
    fn task(id: &str, deps: &str) -> String {
        format!(
            "---\n{{\"id\":\"{id}\",\"codex\":{{\"model\":\"gpt-6-luna\",\"effort\":\"medium\"}},\"depends_on\":{deps},\"preflight\":[[\"echo\",\"ok\"]],\"validation\":[[\"echo\",\"ok\"]]}}\n---\n# {id}\n"
        )
    }
    fn write_config(root: &Path, text: &str) {
        fs::write(root.join("orchestrator.toml"), text).unwrap();
    }
    #[test]
    fn config_versions_paths_commands_and_settings_are_validated() {
        let mut c = ProjectConfig::parse(&config("tasks")).unwrap();
        assert_eq!(c.schema_version, 1);
        assert!(ProjectConfig::parse(&config("../tasks")).is_err());
        assert!(ProjectConfig::parse(&config("/tmp/tasks")).is_err());
        assert!(ProjectConfig::parse(&config("tasks//sub")).is_err());
        let badver = config("tasks").replace("schema_version=1", "schema_version=9");
        assert!(
            ProjectConfig::parse(&badver)
                .unwrap_err()
                .contains("unsupported schema_version")
        );
        let unknown = format!("{}unknown=true\n", config("tasks"));
        assert!(ProjectConfig::parse(&unknown).is_err());
        c.commands.preflight.push(vec![]);
        assert!(c.validate().is_err());
        let bounded =
            config("tasks").replace("request_timeout_seconds=30", "request_timeout_seconds=3601");
        assert!(ProjectConfig::parse(&bounded).is_err());
    }
    #[test]
    fn shipped_template_parses() {
        let template = parse_task(include_bytes!("../examples/task-template.md")).unwrap();
        assert_eq!(template.id, "ORCH-0001");
    }
    #[test]
    fn task_identity_and_batch_are_independent() {
        for (id, key) in [
            ("B3-0001", "B3"),
            ("B123-0001", "B123"),
            ("LEDGER-0001", "LEDGER-0001"),
            ("CORE-MONEY-0001", "CORE-MONEY-0001"),
        ] {
            let bytes = task(id, "[]");
            let parsed = parse_task(bytes.as_bytes()).unwrap();
            assert_eq!(parsed.batch_key(), key);
            let grouped = bytes.replacen('{', r#"{"batch":"WAVE-12","#, 1);
            assert_eq!(
                parse_task(grouped.as_bytes()).unwrap().batch_key(),
                "WAVE-12"
            );
            assert!(parse_task(grouped.replace("WAVE-12", "../main").as_bytes()).is_err());
        }
        for id in [
            "A-1",
            "A--0001",
            "A-00000",
            "X/../Y-0001",
            "-0001",
            "é-0001",
            "a-0001",
        ] {
            assert!(parse_task(task(id, "[]").as_bytes()).is_err(), "{id}");
        }
    }
    #[test]
    fn parses_exact_eps_bytes_and_stable_sha256() {
        let bytes = task("B1-0001", "[]").into_bytes();
        let parsed = parse_task(&bytes).unwrap();
        assert_eq!(parsed.id, "B1-0001");
        let dir = root();
        write_config(&dir, &config("tasks"));
        fs::write(dir.join("tasks/B1-0001.md"), &bytes).unwrap();
        fs::write(dir.join("tasks/README.md"), "not a task").unwrap();
        let a = Project::load(&dir).unwrap();
        let b = Project::load(&dir).unwrap();
        assert_eq!(a.tasks.len(), 1);
        assert_eq!(a.tasks[0].bytes, bytes);
        assert_eq!(a.tasks[0].sha256, b.tasks[0].sha256);
        assert_eq!(a.tasks[0].sha256, format!("{:x}", Sha256::digest(&bytes)));
        let effective = a
            .effective(&a.tasks[0], Some("custom-model"), Some("high"))
            .unwrap();
        assert_eq!(effective.model, "custom-model");
        assert_eq!(effective.effort, "high");
        assert_eq!(effective.preflight.len(), 2);
        assert_eq!(effective.validation.len(), 2);
    }
    #[test]
    fn uses_project_defaults_when_task_omits_model_and_effort() {
        let dir = root();
        write_config(&dir, &config("tasks"));
        let bytes = task("B1-0001", "[]").replace(
            "\"codex\":{\"model\":\"gpt-6-luna\",\"effort\":\"medium\"}",
            "\"codex\":{}",
        );
        fs::write(dir.join("tasks/B1-0001.md"), bytes).unwrap();
        let project = Project::load(&dir).unwrap();
        let effective = project.effective(&project.tasks[0], None, None).unwrap();
        assert_eq!(effective.model, "gpt-6-luna");
        assert_eq!(effective.effort, "medium");
    }
    #[test]
    fn rejects_malformed_frontmatter_invalid_metadata_and_empty_validation() {
        for bytes in [
            b"# no metadata".as_slice(),
            b"---\n{bad}\n---\n",
            b"---\n{\"id\":\"B1-0001\"}\n---\n",
        ] {
            assert!(parse_task(bytes).is_err());
        }
        let empty_validation = task("B1-0001", "[]")
            .replace("\"validation\":[[\"echo\",\"ok\"]]", "\"validation\":[]");
        assert!(parse_task(empty_validation.as_bytes()).is_err());
    }
    #[test]
    fn rejects_duplicate_unknown_self_and_filename_mismatch() {
        let dir = root();
        write_config(&dir, &config("tasks"));
        fs::write(
            dir.join("tasks/B1-0001.md"),
            task("B1-0001", "[\"B9-9999\"]"),
        )
        .unwrap();
        assert!(
            Project::load(&dir)
                .unwrap_err()
                .contains("unknown dependency")
        );
        fs::write(
            dir.join("tasks/B1-0001.md"),
            task("B1-0001", "[\"B1-0001\"]"),
        )
        .unwrap();
        assert!(
            Project::load(&dir)
                .unwrap_err()
                .contains("depends on itself")
        );
        fs::write(dir.join("tasks/B1-0001.md"), task("B1-0002", "[]")).unwrap();
        assert!(
            Project::load(&dir)
                .unwrap_err()
                .contains("filename does not match")
        );
    }
    #[test]
    fn rejects_duplicate_ids_and_escaping_task_symlinks() {
        let dir = root();
        write_config(&dir, &config("tasks"));
        fs::write(dir.join("tasks/B1-0001.md"), task("B1-0001", "[]")).unwrap();
        fs::write(dir.join("tasks/B1-0001-copy.md"), task("B1-0001", "[]")).unwrap();
        assert!(
            Project::load(&dir)
                .unwrap_err()
                .contains("duplicate task id")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = root().join("outside.md");
            fs::write(&outside, task("B1-0002", "[]")).unwrap();
            fs::remove_file(dir.join("tasks/B1-0001-copy.md")).unwrap();
            symlink(outside, dir.join("tasks/B1-0002-escape.md")).unwrap();
            assert!(
                Project::load(&dir)
                    .unwrap_err()
                    .contains("outside tasks directory")
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn rejects_task_directory_symlink_escape() {
        use std::os::unix::fs::symlink;
        let dir = root();
        let outside = root().join("tasks");
        fs::remove_dir(dir.join("tasks")).unwrap();
        symlink(&outside, dir.join("tasks")).unwrap();
        write_config(&dir, &config("tasks"));
        assert!(
            Project::load(&dir)
                .unwrap_err()
                .contains("outside project root")
        );
    }
}
