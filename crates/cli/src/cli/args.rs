//! Clap command grammar for `kiban`.

mod analysis;
mod artifacts;
mod grammars;
mod imports;
mod refactor;
mod task_queue;
mod workspace;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueHint};
use ctl_core::{
    completion::CompletionCommand,
    prelude::{EnvPrefix as _, OutputArgs},
};
use kiban_core::plan::{
    GuardToggle, HistoryCliOverrides, NestedIgnoreOverride, validate_nested_filename,
};
use kiban_lsp_client::CliLspOverride;

pub use self::{
    analysis::{
        ArchArgs, ArchDsmArgs, ArchSubcommand, AstArgs, LuauApiArgs, MapArgs, PreflightArgs,
        SearchArgs, TestRuleArgs,
    },
    artifacts::ArtifactArgs,
    grammars::DynamicGrammarArgs,
    imports::OrganizeImportsArgs,
    refactor::{ExtractFileArgs, RefactorArgs, RefactorSubcommand},
    task_queue::TaskQueueArgs,
    workspace::{
        CheckSizeArgs, IdeArgs, IdeCommand, IdeSetupArgs, LspArgs, McpArgs, PlanArgs, TrustArgs,
    },
};
use super::usage_error;

/// Single-pass repo rule runner, LSP server, and pack runtime.
#[derive(Debug, Parser)]
#[command(
    version,
    about = "Single-pass repo rule runner, LSP server, and pack runtime",
    arg_required_else_help = true,
    env_prefix = "KIBAN"
)]
pub struct Cli {
    /// Output format, color, quiet, and stream flags shared by all commands.
    #[command(flatten)]
    pub output: OutputArgs,
    /// Command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// Top-level `kiban` subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run native rules and checks over repo files.
    Check(Box<CheckArgs>),
    /// Apply fixes and formatters matching `kiban lsp`.
    Fix(FixArgs),
    /// Check a commit message or Git range.
    CommitMsg(CommitMsgArgs),
    /// Run native Git pre-push hooks (`head`, `pushed`, `lockfile`).
    Hook(HookArgs),
    /// Write merged Luau types and user tombi schema.
    Ide(IdeArgs),
    /// Start the LSP server over stdio.
    Lsp(LspArgs),
    /// Start the MCP server over stdio.
    Mcp(McpArgs),
    /// Read Phase 1 config and print the plan or needed tools.
    Plan(PlanArgs),
    /// Manage trust for repo LSP callbacks.
    Trust(TrustArgs),
    /// Check stripped release binary size against configurable byte caps.
    CheckSize(CheckSizeArgs),
    /// Render a token-capped Personalized `PageRank` map and utility hotspots.
    #[command(about = "Render a token-capped Personalized PageRank map and utility hotspots")]
    Map(MapArgs),
    /// Run a sub-30 ms pre-write gate for clashes, clones, boundaries, and
    /// blast radius.
    Preflight(PreflightArgs),
    /// Search workspace files with concrete-syntax Tree-sitter templates.
    Search(SearchArgs),
    /// Rewrite matched syntax templates with safe auto-parens and `EditPlan`.
    #[command(about = "Rewrite matched syntax templates with safe auto-parens and edit plans")]
    Rewrite(RewriteArgs),
    /// Extract shared helpers from clones or syntax templates.
    Refactor(RefactorArgs),
    /// Check architecture boundaries, cycles, containment, and dependency
    /// matrix.
    Arch(ArchArgs),
    /// Print an indented Tree-sitter concrete syntax tree for a file or stdin.
    Ast(AstArgs),
    /// Run a Luau rule inside the Phase-1 sandbox against inline text or
    /// fixtures.
    TestRule(TestRuleArgs),
    /// Print `.d.luau` type stubs and optional runnable configuration examples.
    LuauApi(LuauApiArgs),
    /// Print shell completion scripts.
    #[command(flatten)]
    Completion(CompletionCommand),
}

/// Shared flags controlling Layer-2 language server attachment.
#[derive(Debug, Clone, Copy, Default, Args)]
pub struct LspBridgeArgs {
    /// Enable external language server enrichment for candidate spans.
    #[arg(long, conflicts_with = "no_lsp")]
    pub lsp: bool,
    /// Disable external language server attachment.
    #[arg(long, conflicts_with_all = ["lsp", "deep"])]
    pub no_lsp: bool,
    /// Enable deep semantic enrichment via installed language servers.
    #[arg(long, conflicts_with = "no_lsp")]
    pub deep: bool,
}

impl From<LspBridgeArgs> for CliLspOverride {
    fn from(flags: LspBridgeArgs) -> Self {
        match (flags.no_lsp, flags.lsp || flags.deep) {
            (true, _) => Self::ForceOff,
            (false, true) => Self::ForceAuto,
            (false, false) => Self::Inherit,
        }
    }
}

/// Flags controlling bounded git co-change and unfinished-migration guards.
#[derive(Debug, Clone, Copy, Default, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clap boolean flags for git co-change and migration guards"
)]
pub struct HistoryGuardArgs {
    /// Enable bounded git co-change partner checks on diff runs.
    #[arg(long, overrides_with = "no_co_change")]
    pub co_change: bool,
    /// Disable git co-change partner checks.
    #[arg(long, overrides_with = "co_change")]
    pub no_co_change: bool,
    /// Override maximum non-merge commits mined for co-change history.
    #[arg(long, value_name = "N")]
    pub co_change_window: Option<usize>,
    /// Enable declarative and heuristic unfinished-migration guards.
    #[arg(long, overrides_with = "no_migration_guard")]
    pub migration_guard: bool,
    /// Disable unfinished-migration guards.
    #[arg(long, overrides_with = "migration_guard")]
    pub no_migration_guard: bool,
}

impl From<HistoryGuardArgs> for HistoryCliOverrides {
    fn from(flags: HistoryGuardArgs) -> Self {
        let co_change = match (flags.no_co_change, flags.co_change) {
            (true, _) => GuardToggle::ForceOff,
            (false, true) => GuardToggle::ForceOn,
            (false, false) => GuardToggle::Inherit,
        };
        let migration_guard = match (flags.no_migration_guard, flags.migration_guard) {
            (true, _) => GuardToggle::ForceOff,
            (false, true) => GuardToggle::ForceOn,
            (false, false) => GuardToggle::Inherit,
        };
        Self {
            co_change,
            co_change_window: flags.co_change_window,
            migration_guard,
        }
    }
}

/// Shared flags controlling nested per-folder ignore file walking.
#[derive(Debug, Clone, Default, Args)]
pub struct NestedIgnoreArgs {
    /// Enable walking nested per-folder ignore files (overrides Luau config).
    #[arg(long, conflicts_with = "no_nested_ignore")]
    pub nested_ignore: bool,
    /// Disable walking nested per-folder ignore files and use root rules only.
    #[arg(long, conflicts_with = "nested_ignore")]
    pub no_nested_ignore: bool,
    /// Filename scanned for nested per-folder ignore rules (default
    /// `.kibanignore`).
    #[arg(long, value_name = "NAME")]
    pub nested_ignore_file: Option<String>,
    /// Maximum directory depth below the repo root for nested ignore walking.
    #[arg(long, value_name = "N")]
    pub nested_ignore_max_depth: Option<usize>,
}

impl NestedIgnoreArgs {
    /// Validates and converts these CLI flags into a [`NestedIgnoreOverride`].
    ///
    /// # Errors
    ///
    /// Returns a usage error if `--nested-ignore-file` is empty or contains
    /// path separators.
    pub fn resolve_override(&self) -> Result<NestedIgnoreOverride> {
        if let Some(name) = self.nested_ignore_file.as_deref() {
            validate_nested_filename(name).map_err(|err| usage_error(err.to_string()))?;
        }
        let enabled = match (self.no_nested_ignore, self.nested_ignore) {
            (true, _) => Some(false),
            (false, true) => Some(true),
            (false, false) => None,
        };
        Ok(NestedIgnoreOverride::builder()
            .maybe_enabled(enabled)
            .maybe_filename(self.nested_ignore_file.clone())
            .maybe_max_depth(self.nested_ignore_max_depth)
            .build())
    }
}

/// Arguments for `kiban check`.
#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clap boolean flags for kiban check"
)]
pub struct CheckArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Named profile from `kiban.luau` or `.kiban/*.luau`.
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,
    /// Apply safe fixes in place and re-check edited files.
    #[arg(long)]
    pub fix: bool,
    /// Preview `--fix` edits as unified diffs without writing files to disk.
    #[arg(long)]
    pub dry_run: bool,
    /// Minimum confidence in `[0.0, 1.0]` required before `--fix` writes edits.
    #[arg(long, value_name = "SCORE")]
    pub min_confidence: Option<f32>,
    /// Check only files changed against the default branch.
    #[arg(long)]
    pub changed: bool,
    /// Skip cached entries and write nothing to the local cache.
    #[arg(long)]
    pub no_cache: bool,
    /// Path to the local cache file.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub cache_file: Option<PathBuf>,
    /// Remote BLAKE3 cache URL (`https://`, `http://`, `file://`).
    #[arg(long, value_name = "URL")]
    pub cache_url: Option<String>,
    /// Shared secret for BLAKE3 MAC checks on remote cache files.
    #[arg(long, value_name = "KEY")]
    pub cache_signing_key: Option<String>,
    /// Upload updated cache snapshots to the remote cache.
    #[arg(long)]
    pub cache_write: bool,
    /// Include generated and minified files instead of auto-skipping them.
    #[arg(long)]
    pub generated: bool,
    /// Override unused-ignore audit level (`ignore`, `warn`, or `error`).
    #[arg(long, value_name = "LEVEL")]
    pub on_unused_ignore: Option<String>,
    /// Override missing-reason audit level (`ignore`, `warn`, or `error`).
    #[arg(long, value_name = "LEVEL")]
    pub on_missing_reason: Option<String>,
    /// Override unused-disable audit level (`ignore`, `warn`, or `error`).
    #[arg(long, value_name = "LEVEL")]
    pub on_unused_disable: Option<String>,
    /// Record current finding counts into `.kiban/suppressions.toml`.
    #[arg(long, conflicts_with = "prune_suppressions")]
    pub suppress_all: bool,
    /// Lower saved counts in `.kiban/suppressions.toml` to match live hits.
    #[arg(long, conflicts_with = "suppress_all")]
    pub prune_suppressions: bool,
    /// Include per-rule timing totals in microseconds.
    #[arg(long)]
    pub timings: bool,
    /// Gate only findings new relative to a Git ref without a committed
    /// baseline file.
    #[arg(long, value_name = "GIT_REF")]
    pub baseline_from_ref: Option<String>,
    /// Fail when parse errors, dynamic imports, shallow history, or
    /// stale/missing offline artifacts reduce coverage.
    #[arg(long)]
    pub require_evidence: bool,
    /// Git co-change and unfinished-migration guard flags.
    #[command(flatten)]
    pub history: HistoryGuardArgs,
    /// Offline `index.scip`, lookup-table, and compiler JSON artifact flags.
    #[command(flatten)]
    pub artifacts: ArtifactArgs,
    /// External language server flags.
    #[command(flatten)]
    pub lsp: LspBridgeArgs,
    /// Nested per-folder ignore file flags.
    #[command(flatten)]
    pub nested_ignore: NestedIgnoreArgs,
    /// Style-preserving import organization flags.
    #[command(flatten)]
    pub imports: OrganizeImportsArgs,
    /// Task-queue suppression validation flags.
    #[command(flatten)]
    pub task_queue: TaskQueueArgs,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
    /// Optional rule, check, or group selectors (for example `rust/*`).
    #[arg(value_name = "SELECTOR")]
    pub selectors: Vec<String>,
}

/// Arguments for `kiban fix`.
#[derive(Debug, Args)]
pub struct FixArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Fix only files changed against the default branch.
    #[arg(long)]
    pub changed: bool,
    /// Preview edits as unified diffs without writing files to disk.
    #[arg(long)]
    pub dry_run: bool,
    /// Minimum confidence in `[0.0, 1.0]` required before writing edits.
    #[arg(long, value_name = "SCORE")]
    pub min_confidence: Option<f32>,
    /// Nested per-folder ignore file flags.
    #[command(flatten)]
    pub nested_ignore: NestedIgnoreArgs,
    /// Style-preserving import organization flags.
    #[command(flatten)]
    pub imports: OrganizeImportsArgs,
    /// Task-queue suppression validation flags.
    #[command(flatten)]
    pub task_queue: TaskQueueArgs,
}

/// Arguments for `kiban commit-msg`.
#[derive(Debug, Args)]
pub struct CommitMsgArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Read the commit message from stdin.
    #[arg(long, conflicts_with_all = ["rev", "file"])]
    pub stdin: bool,
    /// Check a Git ref or range (for example `HEAD` or `main..HEAD`).
    #[arg(long, value_name = "REV", conflicts_with_all = ["stdin", "file"])]
    pub rev: Option<String>,
    /// Commit message file to check (such as `.git/COMMIT_EDITMSG`).
    #[arg(
        value_name = "FILE",
        value_hint = ValueHint::FilePath,
        required_unless_present_any = ["stdin", "rev"]
    )]
    pub file: Option<PathBuf>,
}

/// Arguments for `kiban hook`.
#[derive(Debug, Args)]
pub struct HookArgs {
    /// Native Git hook target to run.
    #[command(subcommand)]
    pub command: HookCommand,
}

/// Subcommands under `kiban hook`.
#[derive(Debug, Subcommand)]
pub enum HookCommand {
    /// Block direct pushes to protected branches.
    Head(HookCommonArgs),
    /// Scan pushed commits for policy and secret errors.
    Pushed(HookPushedArgs),
    /// Check lockfile drift against manifest edits.
    Lockfile(HookLockfileArgs),
}

/// Shared options for `kiban hook` subcommands.
#[derive(Debug, Args)]
pub struct HookCommonArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
}

/// Arguments for `kiban hook pushed`.
#[derive(Debug, Args)]
pub struct HookPushedArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Skip gitleaks when scanning pushed commits.
    #[arg(long)]
    pub no_gitleaks: bool,
}

/// Arguments for `kiban hook lockfile`.
#[derive(Debug, Args)]
pub struct HookLockfileArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Run in Git `pre-push` mode and read ref updates from stdin.
    #[arg(long)]
    pub pre_push: bool,
}

/// Arguments for `kiban rewrite`.
#[derive(Debug, Args)]
pub struct RewriteArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Target Tree-sitter language key (for example `rust`, `typescript`,
    /// `go`).
    #[arg(long, value_name = "LANG")]
    pub lang: String,
    /// Concrete-syntax search pattern.
    #[arg(long, value_name = "PATTERN")]
    pub pattern: String,
    /// Concrete-syntax replacement template.
    #[arg(long, value_name = "TEMPLATE")]
    pub replace: String,
    /// Optional pure sandboxed Luau boolean filter receiving `captures`.
    #[arg(long = "where", value_name = "LUAU")]
    pub where_luau: Option<String>,
    /// Optional pure sandboxed Luau transform body returning replacement text.
    #[arg(long = "transform", value_name = "LUAU")]
    pub transform_luau: Option<String>,
    /// Preview unified diffs without writing changes to disk.
    #[arg(long)]
    pub dry_run: bool,
    /// Minimum confidence in `[0.0, 1.0]` required before writing edits.
    #[arg(long, value_name = "SCORE")]
    pub min_confidence: Option<f32>,
    /// Disable Tree-sitter re-parse auto-parenthesization.
    #[arg(long)]
    pub no_auto_parens: bool,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
}
