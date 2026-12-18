//! Typed CLI lifecycle, [`ctl_core::App`] wiring, and subcommand dispatch.

mod args;
mod check;
mod fix;
mod formats;
mod hooks;
mod ide;
mod lsp;
mod output;
mod plan;
mod trust;

use std::num::NonZeroU8;
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::Result;
use ctl_core::catalog::skill::SkillProse;
use ctl_core::catalog::{CommandHints, CommandMeta, ErrorKindDoc, Exposure};
use ctl_core::prelude::*;
use ctl_core::shell;
use kiban_core::plan::TargetOs;
use kiban_core::private_io;
use kiban_luau::loader::has_config;

pub use self::args::{
    CheckArgs, Cli, Command, CommitMsgArgs, FixArgs, HookArgs, HookCommand, HookCommonArgs,
    HookLockfileArgs, HookPushedArgs, IdeArgs, IdeCommand, IdeSetupArgs, LspArgs, PlanArgs,
    TrustArgs,
};
use self::check::run_check_cmd;
use self::fix::run_fix_cmd;
use self::formats::kiban_formats;
use self::hooks::{run_commit_msg_cmd, run_hook_cmd};
use self::ide::run_ide_cmd;
use self::lsp::run_lsp_cmd;
pub use self::output::{
    CheckOutcome, CliOutput, DiagnosticsOutcome, EmptyOutcome, FixOutcome, TrustOutcome,
};
use self::plan::run_plan_cmd;
use self::trust::run_trust_cmd;

const USAGE_EXIT: NonZeroU8 = NonZeroU8::MIN.saturating_add(1);

/// Builds the configured [`App`] for `kiban`.
#[must_use]
pub fn build_app() -> App<Cli> {
    let usage = ErrorKindDoc::new("usage", 2, "Invalid CLI arguments, profile, or selector");
    let runtime = ErrorKindDoc::new(
        "runtime",
        1,
        "Config, rule evaluation, hook, or I/O failure",
    );

    App::<Cli>::new("kiban")
        .mounted_as("kiban")
        .formats(kiban_formats())
        .completion()
        .command_meta(
            CommandMeta::new(["check"])
                .hints(CommandHints::new().idempotent())
                .error(usage.clone())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["fix"])
                .hints(CommandHints::new().idempotent())
                .error(usage.clone())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["commit-msg"])
                .expose(Exposure::default().hide_from_mcp())
                .hints(CommandHints::new().read_only().idempotent())
                .error(usage.clone())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["hook", "head"])
                .expose(Exposure::default().hide_from_mcp())
                .hints(CommandHints::new().read_only().idempotent())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["hook", "pushed"])
                .expose(Exposure::default().hide_from_mcp())
                .hints(CommandHints::new().read_only().idempotent())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["hook", "lockfile"])
                .expose(Exposure::default().hide_from_mcp())
                .hints(CommandHints::new().read_only().idempotent())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["ide", "setup"])
                .hints(CommandHints::new().idempotent())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["lsp"])
                .expose(Exposure::default().hide_from_mcp())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["mcp"])
                .expose(Exposure::default().hide_from_mcp())
                .error(runtime.clone()),
        )
        .command_meta(
            CommandMeta::new(["plan"])
                .hints(CommandHints::new().read_only().idempotent())
                .error(usage.clone())
                .error(runtime.clone())
                .as_resource(),
        )
        .command_meta(
            CommandMeta::new(["trust"])
                .expose(Exposure::default().hide_from_mcp())
                .hints(CommandHints::new().idempotent())
                .error(usage)
                .error(runtime),
        )
        .with_skill_prose(skill_prose())
        .view(|cli| match &cli.command {
            Command::Completion(_) => shell::view(cli.output.format),
            Command::Check(_)
            | Command::Fix(_)
            | Command::CommitMsg(_)
            | Command::Hook(_)
            | Command::Ide(_)
            | Command::Lsp(_)
            | Command::Mcp
            | Command::Plan(_)
            | Command::Trust(_) => cli.output.view(),
        })
}

/// Executes one parsed [`Cli`] command and returns its typed [`CliOutput`].
///
/// # Errors
///
/// Returns an [`anyhow::Error`] (wrapped with [`CommandError`] for usage
/// errors) when evaluating config, running rules or hooks, or serving stdio
/// protocols fails.
pub fn execute(cli: Cli) -> Result<CliOutput> {
    let Cli { output, command } = cli;
    match command {
        Command::Check(args) => run_check_cmd(args, output.format),
        Command::Fix(args) => run_fix_cmd(args),
        Command::CommitMsg(args) => run_commit_msg_cmd(args),
        Command::Hook(args) => run_hook_cmd(args),
        Command::Ide(args) => run_ide_cmd(args),
        Command::Lsp(args) => run_lsp_cmd(args),
        Command::Mcp => {
            private_io::harden_server_process();
            build_app().mcp_server(execute).serve_stdio()?;
            Ok(CliOutput::Empty(EmptyOutcome::default()))
        }
        Command::Plan(args) => run_plan_cmd(args),
        Command::Trust(args) => run_trust_cmd(args),
        Command::Completion(args) => Ok(CliOutput::Script(args.script("kiban")?)),
    }
}

pub(super) fn resolve_root(root: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = root {
        return Ok(path);
    }
    let cwd = env::current_dir()
        .map_err(|err| anyhow::anyhow!("cannot read current directory: {err}"))?;
    Ok(discover_repo_root(&cwd))
}

#[cfg(unix)]
const SHARED_DIR_BITS: u32 = 0o1002;

struct WalkBoundaries {
    home: Option<PathBuf>,
    temp: Option<PathBuf>,
    #[cfg(unix)]
    process_uid: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkPosition {
    Start,
    Ancestor,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GitPresence {
    Present,
    Absent,
}

impl WalkBoundaries {
    fn detect() -> Self {
        let home = env::var_os("HOME")
            .filter(|raw| !raw.is_empty())
            .and_then(|raw| fs::canonicalize(raw).ok());
        let temp = fs::canonicalize(env::temp_dir()).ok();
        #[cfg(unix)]
        let process_uid = private_io::current_uid();
        Self {
            home,
            temp,
            #[cfg(unix)]
            process_uid,
        }
    }

    fn should_probe(
        &self,
        dir: &Path,
        marker: &Path,
        position: WalkPosition,
        git: GitPresence,
    ) -> bool {
        if position == WalkPosition::Start {
            return true;
        }
        if dir.parent().is_none() || self.temp.as_deref() == Some(dir) {
            return false;
        }
        #[cfg(unix)]
        if !self.is_trusted_ancestor(dir) {
            return false;
        }
        if self.home.as_deref() == Some(dir) {
            if git != GitPresence::Present {
                return false;
            }
            #[cfg(unix)]
            if entry_uid(marker) != Some(self.process_uid) {
                return false;
            }
            return true;
        }
        let _ = marker;
        true
    }

    #[cfg(unix)]
    fn is_trusted_ancestor(&self, dir: &Path) -> bool {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

        let Ok(meta) = fs::symlink_metadata(dir) else {
            return false;
        };
        let mode = meta.permissions().mode();
        meta.uid() == self.process_uid && (mode & SHARED_DIR_BITS) == 0
    }
}

#[cfg(unix)]
fn entry_uid(path: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;

    fs::symlink_metadata(path).ok().map(|meta| meta.uid())
}

fn discover_repo_root(cwd: &Path) -> PathBuf {
    let Ok(canonical_start) = fs::canonicalize(cwd) else {
        return cwd.to_path_buf();
    };
    let boundaries = WalkBoundaries::detect();
    let mut git_root: Option<PathBuf> = None;
    let mut cursor = Some(canonical_start.as_path());
    while let Some(dir) = cursor {
        let position = if dir == canonical_start {
            WalkPosition::Start
        } else {
            WalkPosition::Ancestor
        };
        let marker = dir.join(".git");
        let git = if marker.try_exists().unwrap_or(false) {
            GitPresence::Present
        } else {
            GitPresence::Absent
        };
        if !boundaries.should_probe(dir, &marker, position, git) {
            break;
        }
        if has_config(dir) {
            return dir.to_path_buf();
        }
        if git == GitPresence::Present {
            git_root = Some(dir.to_path_buf());
            break;
        }
        cursor = dir.parent();
    }
    git_root.unwrap_or_else(|| cwd.to_path_buf())
}

pub(super) fn usage_error(message: impl Into<String>) -> anyhow::Error {
    CommandError::new(message)
        .code("usage")
        .exit_code(USAGE_EXIT)
        .into()
}

pub(crate) const fn current_host_os() -> Option<TargetOs> {
    if cfg!(target_os = "macos") {
        Some(TargetOs::Macos)
    } else if cfg!(target_os = "linux") {
        Some(TargetOs::Linux)
    } else {
        None
    }
}

fn skill_prose() -> SkillProse {
    SkillProse::new()
        .trigger(
            "Use in repositories with `.config/kiban.luau`, `.config/kiban/`, `kiban.luau`, or `.kiban/` to run rules, checks, Git hooks, IDE setup, or the LSP server.",
        )
        .constraint(
            "Keep Phase 1 files (`.config/kiban.luau`, `.config/kiban/*.luau`, `kiban.luau`, `.kiban/*.luau`) pure and free of IO.",
        )
        .constraint(
            "Put external packs under `.config/kiban/packs/`, `.kiban/packs/`, `.pm/kiban/`, `$PM_STATE_DIR/env/<hash>/kiban/`, `$KIBAN_PACKS_DIR`, or `<prefix>/share/kiban/`.",
        )
        .constraint("Built-in `@std/*` packs always win over external packs with the same name.")
        .constraint("Run `kiban trust` before repo-local Phase 2 callbacks run inside `kiban lsp`.")
        .workflow("Run `kiban plan --json` or `kiban plan --profile pre-push --tools` to inspect the active config and required tools.")
        .workflow("Run `kiban check --format json` to evaluate active rules and Luau checks, or add `--fix` to apply safe autofixes.")
        .workflow("Run `kiban ide setup --json` to regenerate merged Luau type declarations and the baseline JSON Schema.")
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;
    use ctl_core::parser;

    use super::{Cli, build_app};

    #[test]
    fn cli_debug_assert_and_catalog() {
        parser::verify::<Cli>();
        let _ = Cli::command();
        let catalog = build_app().catalog();
        assert_eq!(catalog.name, "kiban", "catalog carries binary name");
        assert!(catalog.command(&["check"]).is_some(), "check in catalog");
        assert!(catalog.command(&["plan"]).is_some(), "plan in catalog");
    }
}
