//! CLI flags for map, preflight, search, arch, and rule tools.

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueHint};

use super::{ArtifactArgs, DynamicGrammarArgs, LspBridgeArgs, NestedIgnoreArgs};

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
