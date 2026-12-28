//! Typed CLI lifecycle, [`ctl_core::App`] wiring, and subcommand dispatch.

mod args;
mod check;
mod fix;
pub(crate) mod formats;
mod hooks;
mod ide;
mod lsp;
mod output;
mod plan;
mod size_budget;
mod skill;
mod trust;

use std::{
    env, fs,
    mem::DropGuard,
    num::NonZeroU8,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Result, anyhow};
use ctl_core::{prelude::*, shell};
use kiban_core::{plan::TargetOs, private_io};
use kiban_luau::loader::has_config;

pub use self::{
    args::{
        ArchArgs, ArchDsmArgs, ArchSubcommand, ArtifactArgs, AstArgs, CheckArgs, CheckSizeArgs,
        Cli, Command, CommitMsgArgs, DynamicGrammarArgs, ExtractFileArgs, FixArgs, HookArgs,
        HookCommand, HookCommonArgs, HookLockfileArgs, HookPushedArgs, IdeArgs, IdeCommand,
        IdeSetupArgs, LspArgs, LspBridgeArgs, LuauApiArgs, MapArgs, McpArgs, NestedIgnoreArgs,
        OrganizeImportsArgs, PlanArgs, PreflightArgs, RefactorArgs, RefactorSubcommand,
        RewriteArgs, SearchArgs, TestRuleArgs, TrustArgs,
    },
    output::{CheckOutcome, CliOutput, DiagnosticsOutcome, EmptyOutcome, FixOutcome, TrustOutcome},
    size_budget::{BudgetStatus, SectionSize, SizeBudgetOutcome, SizeMetricReport},
};
use self::{
    check::run_check_cmd,
    fix::run_fix_cmd,
    formats::kiban_formats,
    hooks::{run_commit_msg_cmd, run_hook_cmd},
    ide::run_ide_cmd,
    lsp::run_lsp_cmd,
    plan::run_plan_cmd,
    size_budget::run_check_size_cmd,
    skill::{command_meta, skill_doc},
    trust::run_trust_cmd,
};
use crate::commands::{
    run_arch_cmd, run_ast_cmd, run_luau_api_cmd, run_map_cmd, run_mcp_cmd, run_preflight_cmd,
    run_refactor_cmd, run_rewrite_cmd, run_search_cmd, run_test_rule_cmd,
};

const USAGE_EXIT: NonZeroU8 = NonZeroU8::MIN.saturating_add(1);

/// Builds the configured [`App`] for `kiban`.
#[must_use]
pub fn build_app() -> App<Cli> {
    App::<Cli>::new("kiban")
        .mounted_as("kiban")
        .formats(kiban_formats())
        .completion()
        .command_metas(command_meta())
        .skill(skill_doc())
        .view(|cli| match &cli.command {
            Command::Completion(_) => shell::view(cli.output.format),
            Command::Check(_)
            | Command::CheckSize(_)
            | Command::Fix(_)
            | Command::CommitMsg(_)
            | Command::Hook(_)
            | Command::Ide(_)
            | Command::Lsp(_)
            | Command::Map(_)
            | Command::Mcp(_)
            | Command::Plan(_)
            | Command::Preflight(_)
            | Command::Refactor(_)
            | Command::Arch(_)
            | Command::Ast(_)
            | Command::TestRule(_)
            | Command::LuauApi(_)
            | Command::Rewrite(_)
            | Command::Search(_)
            | Command::Trust(_) => cli.output.view(),
        })
}

static MCP_SERVER_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_mcp_server_active() -> bool {
    MCP_SERVER_ACTIVE.load(Ordering::Acquire)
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
        Command::Check(args) => run_check_cmd(&args, output.format),
        Command::Fix(args) => run_fix_cmd(args),
        Command::CommitMsg(args) => run_commit_msg_cmd(args),
        Command::Hook(args) => run_hook_cmd(args),
        Command::Ide(args) => run_ide_cmd(args),
        Command::Lsp(args) => run_lsp_cmd(args),
        Command::Mcp(args) => {
            private_io::harden_server_process();
            MCP_SERVER_ACTIVE.store(true, Ordering::Release);
            let _reset = DropGuard::new((), |()| {
                MCP_SERVER_ACTIVE.store(false, Ordering::Release);
            });
            run_mcp_cmd(args)
        }
        Command::Plan(args) => run_plan_cmd(args),
        Command::Trust(args) => run_trust_cmd(args),
        Command::CheckSize(args) => run_check_size_cmd(args),
        Command::Map(args) => run_map_cmd(args),
        Command::Preflight(args) => run_preflight_cmd(args),
        Command::Search(args) => run_search_cmd(args),
        Command::Rewrite(args) => run_rewrite_cmd(args),
        Command::Refactor(args) => run_refactor_cmd(args),
        Command::Arch(args) => run_arch_cmd(args),
        Command::Ast(args) => run_ast_cmd(&args),
        Command::TestRule(args) => run_test_rule_cmd(&args),
        Command::LuauApi(args) => Ok(run_luau_api_cmd(&args)),
        Command::Completion(args) => Ok(CliOutput::Script(args.script("kiban")?)),
    }
}

pub(crate) fn resolve_root(root: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = root {
        return Ok(path);
    }
    let cwd = env::current_dir().map_err(|err| anyhow!("cannot read current directory: {err}"))?;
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
        match position {
            WalkPosition::Start => true,
            WalkPosition::Ancestor => {
                let within_bounds = dir.parent().is_some() && self.temp.as_deref() != Some(dir);
                #[cfg(unix)]
                let trusted = within_bounds && self.is_trusted_ancestor(dir);
                #[cfg(not(unix))]
                let trusted = within_bounds;
                trusted
                    && (self.home.as_deref() != Some(dir) || {
                        #[cfg(unix)]
                        {
                            git == GitPresence::Present
                                && entry_uid(marker) == Some(self.process_uid)
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = marker;
                            git == GitPresence::Present
                        }
                    })
            }
        }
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

pub(crate) fn discover_repo_root(cwd: &Path) -> PathBuf {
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

#[cfg(test)]
mod tests;
