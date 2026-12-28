//! CLI flags for task-queue checks.

use anyhow::Result;
use clap::{Args, ValueHint};
use kiban_core::plan::{GuardToggle, TaskQueueOverride, validate_task_source};

use crate::cli::usage_error;

/// Shared CLI flags for task-queue checks.
#[derive(Debug, Clone, Default, Args)]
pub struct TaskQueueArgs {
    /// Check task links against local task files.
    #[arg(long, conflicts_with = "no_task_queue")]
    pub task_queue: bool,
    /// Skip task-link checks even when enabled in config.
    #[arg(long, conflicts_with = "task_queue")]
    pub no_task_queue: bool,
    /// Local YAML or JSON task file path.
    ///
    /// Pass this flag more than once to override `task_queue.sources`.
    #[arg(long = "task-source", value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub task_source: Vec<String>,
}

impl TaskQueueArgs {
    /// Checks these CLI flags and turns them into a [`TaskQueueOverride`].
    ///
    /// # Errors
    ///
    /// Fails with a usage error if any `--task-source` path is empty.
    pub fn resolve_override(&self) -> Result<TaskQueueOverride> {
        for src in &self.task_source {
            validate_task_source(src).map_err(|err| usage_error(err.to_string()))?;
        }
        let toggle = match (self.no_task_queue, self.task_queue) {
            (true, _) => GuardToggle::ForceOff,
            (false, true) => GuardToggle::ForceOn,
            (false, false) => GuardToggle::Inherit,
        };
        Ok(TaskQueueOverride {
            toggle,
            sources: self.task_source.clone(),
        })
    }
}
