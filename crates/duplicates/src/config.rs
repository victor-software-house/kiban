//! Settings and defaults for the `duplicates` rule.

use kiban_core::error::KibanError;
use serde::Deserialize;

/// Rule ID emitted for duplicate code clones.
pub const DUPLICATES_RULE: &str = "duplicates";

/// Default minimum normalized tokens to warn on a repeated block.
pub const DEFAULT_WARN_TOKENS: usize = 35;
/// Default normalized tokens that fail even at two occurrences.
pub const DEFAULT_ERROR_TOKENS: usize = 60;
/// Default minimum source lines to warn on a repeated block.
pub const DEFAULT_WARN_LINES: usize = 5;
/// Default source lines that fail even at two occurrences.
pub const DEFAULT_ERROR_LINES: usize = 10;
/// Default minimum clone count to warn.
pub const DEFAULT_WARN_OCCURRENCES: usize = 2;
/// Default clone count that fails even for small clones.
pub const DEFAULT_ERROR_OCCURRENCES: usize = 3;

/// Controls how local identifiers are hashed inside a clone fragment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IdentifierMode {
    /// Alpha-rename identifiers consistently (`$v0`, `$v1`, ...).
    #[default]
    AlphaRename,
    /// Keep exact identifier text.
    Exact,
}

/// Controls how literal values are hashed inside a clone fragment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LiteralMode {
    /// Normalize literals consistently (`$l0`, `$l1`, ...).
    #[default]
    Normalize,
    /// Keep exact literal text.
    Exact,
}

/// Controls whether test files and test modules are scanned for clones.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TestScope {
    /// Skip test files and inline test modules.
    #[default]
    SkipTests,
    /// Scan test files and inline test modules too.
    IncludeTests,
}

/// Deserialized options for `configure "duplicates" { ... }`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicateOptions {
    /// Minimum normalized tokens for a warning.
    #[serde(default)]
    pub warn_tokens: Option<usize>,
    /// Minimum normalized tokens that fail at two occurrences.
    #[serde(default)]
    pub error_tokens: Option<usize>,
    /// Minimum source lines for a warning.
    #[serde(default)]
    pub warn_lines: Option<usize>,
    /// Minimum source lines that fail at two occurrences.
    #[serde(default)]
    pub error_lines: Option<usize>,
    /// Minimum occurrences for a warning (at least 2).
    #[serde(default)]
    pub warn_occurrences: Option<usize>,
    /// Occurrences that fail even for small clones (at least
    /// `warn_occurrences`).
    #[serde(default)]
    pub error_occurrences: Option<usize>,
    /// Alpha-rename identifiers (`true` by default).
    #[serde(default)]
    pub normalize_identifiers: Option<bool>,
    /// Normalize literals (`true` by default).
    #[serde(default)]
    pub normalize_literals: Option<bool>,
    /// Skip test files and test modules (`true` by default).
    #[serde(default)]
    pub ignore_tests: Option<bool>,
    /// Repository-relative globs skipped by duplicate detection.
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// Validated settings for language-agnostic duplicate detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateConfig {
    /// Minimum normalized tokens to emit a warning.
    pub warn_tokens: usize,
    /// Token count that promotes a two-copy clone to an error.
    pub error_tokens: usize,
    /// Minimum source lines to emit a warning.
    pub warn_lines: usize,
    /// Line count that promotes a two-copy clone to an error.
    pub error_lines: usize,
    /// Minimum copy count to emit a warning.
    pub warn_occurrences: usize,
    /// Copy count that promotes any clone to an error.
    pub error_occurrences: usize,
    /// Identifier normalization mode.
    pub identifier_mode: IdentifierMode,
    /// Literal normalization mode.
    pub literal_mode: LiteralMode,
    /// Test file filtering mode.
    pub test_scope: TestScope,
    /// Glob patterns excluded from clone checks.
    pub exclude: Vec<String>,
}

impl Default for DuplicateConfig {
    fn default() -> Self {
        Self {
            warn_tokens: DEFAULT_WARN_TOKENS,
            error_tokens: DEFAULT_ERROR_TOKENS,
            warn_lines: DEFAULT_WARN_LINES,
            error_lines: DEFAULT_ERROR_LINES,
            warn_occurrences: DEFAULT_WARN_OCCURRENCES,
            error_occurrences: DEFAULT_ERROR_OCCURRENCES,
            identifier_mode: IdentifierMode::AlphaRename,
            literal_mode: LiteralMode::Normalize,
            test_scope: TestScope::SkipTests,
            exclude: Vec::new(),
        }
    }
}

impl DuplicateConfig {
    /// Validates and builds a [`DuplicateConfig`] from [`DuplicateOptions`].
    ///
    /// Lowering only an `error_*` limit clamps its default `warn_*` peer.
    /// Explicit inverted pairs and limits below their minimum fail validation.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when any limit is below its floor or
    /// `error_* < warn_*`.
    pub fn from_options(opts: DuplicateOptions) -> Result<Self, KibanError> {
        let (warn_tokens, error_tokens) = resolve_pair(
            "warn_tokens",
            "error_tokens",
            opts.warn_tokens,
            opts.error_tokens,
            DEFAULT_WARN_TOKENS,
            DEFAULT_ERROR_TOKENS,
            1,
        )?;
        let (warn_lines, error_lines) = resolve_pair(
            "warn_lines",
            "error_lines",
            opts.warn_lines,
            opts.error_lines,
            DEFAULT_WARN_LINES,
            DEFAULT_ERROR_LINES,
            1,
        )?;
        let (warn_occurrences, error_occurrences) = resolve_pair(
            "warn_occurrences",
            "error_occurrences",
            opts.warn_occurrences,
            opts.error_occurrences,
            DEFAULT_WARN_OCCURRENCES,
            DEFAULT_ERROR_OCCURRENCES,
            2,
        )?;

        let identifier_mode = if opts.normalize_identifiers.unwrap_or(true) {
            IdentifierMode::AlphaRename
        } else {
            IdentifierMode::Exact
        };
        let literal_mode = if opts.normalize_literals.unwrap_or(true) {
            LiteralMode::Normalize
        } else {
            LiteralMode::Exact
        };
        let test_scope = if opts.ignore_tests.unwrap_or(true) {
            TestScope::SkipTests
        } else {
            TestScope::IncludeTests
        };

        Ok(Self {
            warn_tokens,
            error_tokens,
            warn_lines,
            error_lines,
            warn_occurrences,
            error_occurrences,
            identifier_mode,
            literal_mode,
            test_scope,
            exclude: opts.exclude,
        })
    }
}

fn resolve_pair(
    warn_key: &str,
    error_key: &str,
    warn_opt: Option<usize>,
    error_opt: Option<usize>,
    default_warn: usize,
    default_error: usize,
    min_value: usize,
) -> Result<(usize, usize), KibanError> {
    if let Some(w) = warn_opt
        && w < min_value
    {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {warn_key} ({w}) must be at least {min_value}"
        )));
    }
    if let Some(e) = error_opt
        && e < min_value
    {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {error_key} ({e}) must be at least {min_value}"
        )));
    }
    let error =
        error_opt.unwrap_or_else(|| warn_opt.map_or(default_error, |w| default_error.max(w)));
    let warn = warn_opt.unwrap_or_else(|| default_warn.min(error));
    if error < warn {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {error_key} ({error}) must be at least {warn_key} ({warn})"
        )));
    }
    Ok((warn, error))
}
