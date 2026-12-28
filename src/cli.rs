use clap::{Args, Parser, Subcommand};

fn nonblank(s: &str) -> Result<String, String> {
    if s.trim().is_empty() || s.starts_with("--") {
        Err("expected a nonempty value".into())
    } else {
        Ok(s.into())
    }
}

#[derive(Parser)]
#[command(version, about)]
pub struct Cli {
    #[arg(global = true, long, value_parser = nonblank)]
    pub root: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args)]
pub struct Runtime {
    #[arg(long, default_value = "codex", value_parser = nonblank)]
    pub codex: String,
    #[arg(long)]
    pub quiet: bool,
}

#[derive(Args)]
pub struct RunArgs {
    #[command(flatten)]
    pub runtime: Runtime,
    #[arg(long, value_parser = nonblank)]
    pub model: Option<String>,
    #[arg(long, value_parser = nonblank)]
    pub effort: Option<String>,
    #[arg(long)]
    pub interactive: bool,
}

#[derive(Args)]
pub struct Recovery {
    #[command(flatten)]
    pub runtime: Runtime,
    #[arg(long, value_parser = nonblank)]
    pub execution: String,
    #[arg(long, value_parser = nonblank)]
    pub review_candidate_sha256: String,
}

#[derive(Subcommand)]
pub enum Command {
    /// Supervise sequential work under a finite external owner policy.
    RunQueue {
        #[arg(long)]
        id: String,
        #[arg(long)]
        policy: std::path::PathBuf,
        #[arg(long, default_value = "codex")]
        codex: std::path::PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    /// Read persisted decisions without contacting a provider.
    QueueStatus {
        #[arg(long)]
        id: String,
    },
    /// Admit changed requirements at one exact target.
    AdmitRevision {
        #[arg(long)]
        task: String,
        #[arg(long)]
        spec: String,
        #[arg(long)]
        policy: String,
        #[arg(long)]
        head: String,
    },

    /// Execute one task.
    Run {
        #[arg(long, value_parser = nonblank)]
        task: String,
        #[command(flatten)]
        options: RunArgs,
    },
    /// Select the first eligible task.
    Next {
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        options: RunArgs,
    },
    /// Inspect the candidate before admission.
    Candidate {
        #[arg(long, value_parser = nonblank)]
        execution: String,
    },
    Resume(Recovery),
    Continue(Recovery),
    Abandon {
        #[command(flatten)]
        recovery: Recovery,
        #[arg(long, value_parser = nonblank)]
        reason: String,
    },
    Reconcile {
        #[arg(long, value_parser = nonblank)]
        execution: String,
        #[arg(long, default_value = "codex", value_parser = nonblank)]
        codex: String,
        #[arg(long, value_parser = nonblank)]
        review_candidate_sha256: Option<String>,
    },
    /// Admit reviewed changes. Repeat --scope for each reviewed path.
    Validate {
        #[arg(long, value_parser = nonblank)]
        execution: String,
        #[arg(long)]
        admit: bool,
        #[arg(long, value_parser = nonblank)]
        scope: Vec<String>,
    },
    ValidateCommit {
        #[arg(long, value_parser = nonblank)]
        execution: String,
        #[arg(long)]
        admit: bool,
        #[arg(long, value_parser = nonblank)]
        head: String,
    },
    PublishOnly {
        #[arg(long, value_parser = nonblank)]
        task: String,
    },
    RevalidateLegacy {
        #[arg(long, value_parser = nonblank)]
        task: String,
        #[arg(long, value_parser = nonblank)]
        legacy_head: String,
        #[arg(long, value_parser = nonblank)]
        owner: String,
        #[arg(long)]
        admit: bool,
    },
    ImportLegacy {
        #[arg(long, value_parser = nonblank)]
        source: String,
    },
    Sessions {
        #[arg(long, value_parser = nonblank)]
        task: String,
    },
    Report {
        #[arg(long, value_parser = nonblank)]
        task: Option<String>,
        #[arg(long, default_value = "human", value_parser = ["human", "json", "csv"])]
        format: String,
    },
    Logs {
        #[arg(long, value_parser = nonblank, required_unless_present = "task")]
        execution: Option<String>,
        #[arg(long, value_parser = nonblank, required_unless_present = "execution")]
        task: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: i64,
    },
    Project {
        #[command(subcommand)]
        action: Option<ProjectAction>,
    },
    Tasks {
        #[command(subcommand)]
        action: Option<TaskAction>,
    },
    #[command(
        about = concat!("codex-orchestrator ", env!("CARGO_PKG_VERSION"), " agent doctor|models|probe"),
        after_help = "Exit codes: 0 completed, 2 failed, 3 interrupted, 4 unknown outcome"
    )]
    Agent {
        #[arg(long, global = true, default_value = "codex", value_parser = nonblank)]
        codex: String,
        #[command(subcommand)]
        action: Option<AgentAction>,
    },
}

#[derive(Subcommand)]
pub enum ProjectAction {
    Show,
    /// Prepare a detached multi-repository workspace without starting a model.
    Prepare {
        #[arg(long, value_parser = nonblank)]
        task: String,
        /// New directory outside the project and source checkouts.
        #[arg(long)]
        destination: std::path::PathBuf,
        /// Use independent local clones instead of linked worktrees.
        #[arg(long)]
        independent_clones: bool,
    },
}

#[derive(Subcommand)]
pub enum TaskAction {
    /// Check the task graph and emit an owner policy template.
    Check {
        #[arg(long)]
        strict: bool,
    },

    List,
    Status,
    Plan,
    Show {
        #[arg(value_parser = nonblank)]
        id: String,
        #[arg(long, value_parser = nonblank)]
        model: Option<String>,
        #[arg(long, value_parser = nonblank)]
        effort: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum AgentAction {
    Doctor,
    Models,
    /// Run a compatibility check. A model turn requires explicit opt-in.
    Probe {
        #[arg(long)]
        live_turn: bool,
        #[arg(long, requires = "live_turn", value_parser = nonblank)]
        workspace: Option<String>,
        #[arg(long, requires = "live_turn", value_parser = nonblank)]
        model: Option<String>,
        #[arg(long, requires = "live_turn", value_parser = nonblank)]
        resume_thread: Option<String>,
        #[arg(long, requires = "live_turn")]
        interactive: bool,
        #[arg(long, requires = "live_turn")]
        network: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    #[test]
    fn command_graph_and_explicit_scope() {
        Cli::command().debug_assert();
        let args = Cli::try_parse_from([
            "co",
            "validate",
            "--execution",
            "abc",
            "--admit",
            "--scope",
            "a b",
            "--scope",
            "c",
        ])
        .unwrap();
        let Some(Command::Validate {
            scope, admit: true, ..
        }) = args.command
        else {
            panic!("expected admission")
        };
        assert_eq!(scope, ["a b", "c"]);
    }
    #[test]
    fn rejects_ambiguous_or_misplaced_options() {
        for args in [
            &["co", "run", "--task", "  "][..],
            &["co", "next", "--quiet", "--quiet"],
            &["co", "agent", "probe", "--network"],
            &["co", "agent", "doctor", "--live-turn"],
            &[
                "co",
                "resume",
                "--execution",
                "x",
                "--review-candidate-sha256",
                "s",
                "--reason",
                "x",
            ],
            &[
                "co",
                "abandon",
                "--execution",
                "x",
                "--review-candidate-sha256",
                "s",
            ],
            &["co", "validate", "--execution", "x", "--scope", "--admit"],
            &["co", "logs"],
        ] {
            assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
        }
    }
}
