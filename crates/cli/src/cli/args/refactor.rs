//! Flags for `kiban refactor` and `kiban refactor extract-file`.

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueHint};

use super::LspBridgeArgs;

/// Arguments for `kiban refactor`.
#[derive(Debug, Args)]
pub struct RefactorArgs {
    /// Optional subcommand (`extract-file`).
    #[command(subcommand)]
    pub subcommand: Option<RefactorSubcommand>,
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Preview unified diffs without writing files to disk (default).
    #[arg(long)]
    pub dry_run: bool,
    /// Write generated `EditPlan` changes atomically to disk.
    #[arg(
        long,
        conflicts_with = "dry_run",
        help = "Write generated edit plan changes atomically to disk"
    )]
    pub apply: bool,
    /// Name for the extracted shared helper function.
    #[arg(long, value_name = "NAME")]
    pub helper_name: Option<String>,
    /// Minimum confidence in `[0.0, 1.0]` required before `--apply` writes.
    #[arg(long, value_name = "SCORE")]
    pub min_confidence: Option<f32>,
    /// Override leaf-compression ratio required to extract a helper.
    #[arg(long, value_name = "RATIO")]
    pub roi_multiplier: Option<f64>,
    /// Max total params on an extracted helper.
    #[arg(long, value_name = "N")]
    pub max_total_params: Option<usize>,
    /// Max divergence params on an extracted helper.
    #[arg(long, value_name = "N")]
    pub max_divergence_params: Option<usize>,
    /// Language key for `kiban-stm` pattern/replace mode.
    #[arg(long, value_name = "LANG")]
    pub lang: Option<String>,
    /// Concrete-syntax search pattern.
    #[arg(long, value_name = "PATTERN")]
    pub pattern: Option<String>,
    /// Concrete-syntax replacement template.
    #[arg(long, value_name = "TEMPLATE")]
    pub replace: Option<String>,
    /// External language server flags.
    #[command(flatten)]
    pub lsp: LspBridgeArgs,
}

/// Subcommands under `kiban refactor`.
#[derive(Debug, Subcommand)]
pub enum RefactorSubcommand {
    /// Move top-level items into a new or existing file with import splitting
    /// and architecture checks.
    ExtractFile(ExtractFileArgs),
}

/// Arguments for `kiban refactor extract-file`.
#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clap boolean flags for kiban refactor extract-file"
)]
pub struct ExtractFileArgs {
    /// Repo root path (defaults to current dir).
    #[arg(long, value_name = "PATH", value_hint = ValueHint::DirPath)]
    pub dir: Option<PathBuf>,
    /// Source file containing the top-level symbol(s) to move.
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub source: PathBuf,
    /// Top-level symbol name to move (repeat for multiple symbols).
    #[arg(long = "symbol", value_name = "NAME", required = true)]
    pub symbols: Vec<String>,
    /// Target file path (new or existing).
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub target: PathBuf,
    /// Copy matching leading headers (licenses, build tags, pragmas) to new
    /// target files.
    #[arg(long, conflicts_with = "no_preserve_headers")]
    pub preserve_headers: bool,
    /// Skip copying leading headers into new target files.
    #[arg(long, conflicts_with = "preserve_headers")]
    pub no_preserve_headers: bool,
    /// Origin re-export policy (`never`, `public_only`, or `always`).
    #[arg(long, value_name = "POLICY")]
    pub reexport: Option<String>,
    /// Access widening mode for private shared items (`minimal` or `none`).
    #[arg(long, value_name = "MODE")]
    pub visibility_promotion: Option<String>,
    /// Rewrite caller imports that point at moved symbols.
    #[arg(long, conflicts_with = "no_update_callers")]
    pub update_callers: bool,
    /// Leave caller imports unchanged.
    #[arg(long, conflicts_with = "update_callers")]
    pub no_update_callers: bool,
    /// Allow moves that break layer rules by turning errors into warnings.
    #[arg(long, conflicts_with = "enforce_boundaries")]
    pub allow_boundary_violation: bool,
    /// Layer and cycle check mode (`error`, `warn`, or `ignore`).
    #[arg(long, value_name = "MODE", conflicts_with = "allow_boundary_violation")]
    pub enforce_boundaries: Option<String>,
    /// Allow moving items into an existing target file.
    #[arg(long, conflicts_with = "no_allow_existing_target")]
    pub allow_existing_target: bool,
    /// Refuse moves into an existing target file.
    #[arg(long, conflicts_with = "allow_existing_target")]
    pub no_allow_existing_target: bool,
    /// Preview unified diffs without writing files to disk (default).
    #[arg(long)]
    pub dry_run: bool,
    /// Write generated `EditPlan` changes atomically to disk.
    #[arg(
        long,
        conflicts_with = "dry_run",
        help = "Write generated edit plan changes atomically to disk"
    )]
    pub apply: bool,
    /// Minimum confidence in `[0.0, 1.0]` required before `--apply` writes.
    #[arg(long, value_name = "SCORE")]
    pub min_confidence: Option<f32>,
    /// External language server flags.
    #[command(flatten)]
    pub lsp: LspBridgeArgs,
}
