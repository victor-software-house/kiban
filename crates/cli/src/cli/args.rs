//! Clap command grammar for `kiban`.

mod artifacts;
mod grammars;
mod imports;
mod refactor;
mod task_queue;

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
    artifacts::ArtifactArgs,
    grammars::DynamicGrammarArgs,
    imports::OrganizeImportsArgs,
    refactor::{ExtractFileArgs, RefactorArgs, RefactorSubcommand},
    task_queue::TaskQueueArgs,
};
use super::usage_error;
use crate::lsp::LspSessionFlags;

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

/// Arguments for `kiban ide`.
#[derive(Debug, Args)]
pub struct IdeArgs {
    /// IDE setup subcommand.
    #[command(subcommand)]
    pub command: IdeCommand,
}

/// Subcommands under `kiban ide`.
#[derive(Debug, Subcommand)]
pub enum IdeCommand {
    /// Write merged Luau types, baseline schema, and user tombi config.
    Setup(IdeSetupArgs),
}

/// Arguments for `kiban ide setup`.
#[derive(Debug, Args)]
pub struct IdeSetupArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
}

/// Arguments for `kiban lsp`.
#[derive(Debug, Args)]
pub struct LspArgs {
    /// Repo root overriding LSP `workspaceFolders` or `rootUri`.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Runtime session behavior flags.
    #[command(flatten)]
    pub flags: LspSessionFlags,
    /// Nested per-folder ignore file flags.
    #[command(flatten)]
    pub nested_ignore: NestedIgnoreArgs,
    /// Task-queue suppression validation flags.
    #[command(flatten)]
    pub task_queue: TaskQueueArgs,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
}

/// Arguments for `kiban plan`.
#[derive(Debug, Args)]
pub struct PlanArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Print only the sorted list of tools needed for this filter.
    #[arg(long)]
    pub tools: bool,
    /// Named profile to filter active checks and tools.
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,
    /// Named component to filter active checks and tools.
    #[arg(long, value_name = "NAME")]
    pub component: Option<String>,
    /// Named overlay merged on top of the selected profile.
    #[arg(long, value_name = "NAME")]
    pub overlay: Option<String>,
}

/// Arguments for `kiban check-size`.
#[derive(Debug, Args)]
pub struct CheckSizeArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Override maximum compressed archive size in bytes.
    #[arg(long, value_name = "BYTES")]
    pub compressed_max_bytes: Option<u64>,
    /// Override maximum unpacked binary size in bytes.
    #[arg(long, value_name = "BYTES")]
    pub unpacked_max_bytes: Option<u64>,
    /// Override gzip compression level (`1` through `9`).
    #[arg(long, value_name = "LEVEL")]
    pub compression_level: Option<u8>,
    /// Override headroom warning ratio (`0.0 < ratio <= 1.0`).
    #[arg(long, value_name = "RATIO")]
    pub warn_ratio: Option<f64>,
    /// Path to the stripped release binary (defaults to
    /// `target/release/kiban`).
    #[arg(value_name = "BINARY", value_hint = ValueHint::FilePath)]
    pub binary: Option<PathBuf>,
}

/// Arguments for `kiban trust`.
#[derive(Debug, Args)]
pub struct TrustArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Revoke trust for the repo.
    #[arg(long, conflicts_with_all = ["status", "list"])]
    pub revoke: bool,
    /// Print whether the repo is trusted or untrusted.
    #[arg(long, conflicts_with_all = ["revoke", "list"])]
    pub status: bool,
    /// List all trusted repo paths.
    #[arg(long, conflicts_with_all = ["revoke", "status"])]
    pub list: bool,
}

/// Arguments for `kiban map`.
#[derive(Debug, Args)]
pub struct MapArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Maximum token budget for the rendered skeleton.
    #[arg(long, value_name = "N")]
    pub tokens: Option<usize>,
    /// Focused file paths boosted in Personalized `PageRank`.
    #[arg(
        long,
        value_name = "PATH",
        help = "Focused file paths boosted in Personalized PageRank"
    )]
    pub focus: Vec<String>,
    /// Symbol names boosted in graph edge weighting.
    #[arg(long, value_name = "SYMBOL")]
    pub mention: Vec<String>,
    /// Render only cross-file declarations referenced by this file.
    #[arg(long, value_name = "PATH", conflicts_with = "module_api")]
    pub file_context: Option<String>,
    /// Render exported declarations for one module or directory prefix.
    #[arg(long, value_name = "MODULE", conflicts_with = "file_context")]
    pub module_api: Option<String>,
    /// Omit the Shared Utility Hotspots and clash summary section.
    #[arg(long)]
    pub no_hotspots: bool,
    /// Override minimum symbol clash score in `[0.0, 1.0]`.
    #[arg(long, value_name = "SCORE")]
    pub collision_min_score: Option<f64>,
    /// Include test files in cross-module symbol clash detection.
    #[arg(long)]
    pub include_tests: bool,
    /// Nested per-folder ignore file flags.
    #[command(flatten)]
    pub nested_ignore: NestedIgnoreArgs,
}

/// Arguments for `kiban preflight`.
#[derive(Debug, Args)]
pub struct PreflightArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Repository-relative target file path for the proposed symbol or edit.
    #[arg(long, value_name = "PATH")]
    pub target: String,
    /// Proposed or edited symbol name.
    #[arg(long, value_name = "IDENT")]
    pub name: String,
    /// Optional declaration signature for arity matching.
    #[arg(long, value_name = "SIG")]
    pub signature: Option<String>,
    /// Optional code snippet (or `-` to read from stdin) for clone and
    /// boundary previews.
    #[arg(long, value_name = "CODE")]
    pub snippet: Option<String>,
    /// Override minimum symbol clash score in `[0.0, 1.0]`.
    #[arg(long, value_name = "SCORE")]
    pub collision_min_score: Option<f64>,
    /// Include test files in clash detection.
    #[arg(long)]
    pub include_tests: bool,
    /// Maximum results returned per section.
    #[arg(long, value_name = "N")]
    pub max_results: Option<usize>,
    /// Disable zero-config observed module boundary warnings.
    #[arg(long)]
    pub no_observed_boundaries: bool,
    /// Maximum caller hops for blast-radius traversal.
    #[arg(long, value_name = "DEPTH")]
    pub blast_radius_depth: Option<usize>,
    /// External language server flags.
    #[command(flatten)]
    pub lsp: LspBridgeArgs,
}

/// Arguments for `kiban search`.
#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Target Tree-sitter language key (for example `rust`, `typescript`,
    /// `go`).
    #[arg(long, value_name = "LANG")]
    pub lang: String,
    /// Concrete-syntax pattern with `$VAR`, `$_`, and `$$$ARGS` slots.
    #[arg(long, value_name = "PATTERN")]
    pub pattern: String,
    /// Optional pure sandboxed Luau boolean filter receiving `captures`.
    #[arg(long = "where", value_name = "LUAU")]
    pub where_luau: Option<String>,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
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

/// Arguments for `kiban arch`.
#[derive(Debug, Args)]
pub struct ArchArgs {
    /// Optional subcommand (`dsm`).
    #[command(subcommand)]
    pub subcommand: Option<ArchSubcommand>,
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Exit non-zero when parse errors or dynamic imports degrade evidence.
    #[arg(long)]
    pub require_evidence: bool,
    /// Diff observed boundaries and guards against the default branch.
    #[arg(long)]
    pub changed: bool,
    /// Diff observed boundaries and guards against a Git ref.
    #[arg(long, value_name = "GIT_REF")]
    pub baseline_from_ref: Option<String>,
    /// Print step-by-step dead-code confidence math and health score details.
    #[arg(long)]
    pub explain: bool,
    /// Offline `index.scip` and lookup-table artifact flags.
    #[command(flatten)]
    pub artifacts: ArtifactArgs,
    /// External language server flags.
    #[command(flatten)]
    pub lsp: LspBridgeArgs,
}

/// Subcommands under `kiban arch`.
#[derive(Debug, Subcommand)]
pub enum ArchSubcommand {
    /// Render a condensation-ordered Dependency Structure Matrix (DSM).
    Dsm(ArchDsmArgs),
}

/// Arguments for `kiban arch dsm`.
#[derive(Debug, Args)]
pub struct ArchDsmArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// DSM render mode (`json`, `ascii`, or `html`).
    #[arg(long, default_value = "ascii", value_name = "MODE")]
    pub render: String,
    /// Directory grouping depth (`0` for individual files).
    #[arg(long, default_value_t = 2, value_name = "N")]
    pub depth: usize,
    /// Optional glob limiting output to matching modules and direct neighbors.
    #[arg(long, value_name = "GLOB")]
    pub focus: Option<String>,
    /// Show only cyclic strongly connected component blocks.
    #[arg(long)]
    pub cycles_only: bool,
}

/// Arguments for `kiban mcp`.
#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clap boolean flags select daemon, direct stdio, and service install modes"
)]
pub struct McpArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Comma-separated deny-first tool mask (for example
    /// `"-*,kiban_preflight,kiban_symbols"`).
    #[arg(long, value_name = "MASK")]
    pub tools: Option<String>,
    /// Run the shared MCP daemon over a private `0600` Unix domain socket.
    #[arg(long, conflicts_with_all = ["no_daemon", "install_service", "uninstall_service"])]
    pub daemon: bool,
    /// Run MCP directly in-process over stdio without bridging to a daemon.
    #[arg(long, conflicts_with_all = ["daemon", "managed", "install_service", "uninstall_service"])]
    pub no_daemon: bool,
    /// Explicit private Unix socket path for daemon or bridge mode.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub socket: Option<PathBuf>,
    /// Exit the daemon after N seconds with no active requests (`0` disables).
    #[arg(long, value_name = "SECS")]
    pub idle_timeout: Option<u64>,
    /// Bind a managed private socket instead of adopting a service-manager fd.
    #[arg(long, requires = "daemon")]
    pub managed: bool,
    /// Install the socket-activated MCP daemon service (`launchd` or `systemd
    /// --user`).
    #[arg(long, conflicts_with_all = ["daemon", "no_daemon", "uninstall_service"])]
    pub install_service: bool,
    /// Remove the socket-activated MCP daemon service and clean up its socket.
    #[arg(long, conflicts_with_all = ["daemon", "no_daemon", "install_service"])]
    pub uninstall_service: bool,
}

/// Arguments for `kiban ast`.
#[derive(Debug, Args)]
pub struct AstArgs {
    /// Repo root path for loading `.kiban/init.luau` dynamic grammars.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Source file path, or `-` to read from stdin.
    #[arg(value_name = "FILE")]
    pub file: String,
    /// Target Tree-sitter language key (inferred from extension when omitted).
    #[arg(long, value_name = "LANG")]
    pub lang: Option<String>,
    /// Optional maximum syntax tree depth to print.
    #[arg(long, value_name = "N")]
    pub max_depth: Option<usize>,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
}

/// Arguments for `kiban test-rule`.
#[derive(Debug, Args)]
pub struct TestRuleArgs {
    /// Repo root path for loading `.kiban/init.luau` dynamic grammars.
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Path to a `.luau` rule file evaluated in the Phase-1 sandbox.
    #[arg(value_name = "RULE", value_hint = ValueHint::FilePath)]
    pub rule: PathBuf,
    /// Inline snippet text (or `-` to read from stdin) to test the rule
    /// against.
    #[arg(long, value_name = "CODE", conflicts_with = "fixture")]
    pub inline: Option<String>,
    /// Directory containing `expect-violation*` and `expect-clean*` fixtures.
    #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath, conflicts_with = "inline")]
    pub fixture: Option<PathBuf>,
    /// Target Tree-sitter language key override.
    #[arg(long, value_name = "LANG")]
    pub lang: Option<String>,
    /// Dynamic Tree-sitter grammar loading flags.
    #[command(flatten)]
    pub grammars: DynamicGrammarArgs,
}

/// Arguments for `kiban luau-api`.
#[derive(Debug, Args)]
pub struct LuauApiArgs {
    /// Append curated runnable examples covering every configurable block.
    #[arg(long)]
    pub examples: bool,
}
