//! Policy settings for ignores, inline mutes, breakers, and count ratchets.

use serde::{Deserialize, Serialize};

use super::Severity;
use crate::error::KibanError;

/// Default LSP debounce window in milliseconds for `didChange` peer checks.
pub const DEFAULT_LSP_DEBOUNCE_MS: u64 = 250;

/// Tunable LSP debounce and peer-check settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspPolicyConfig {
    /// Delay in milliseconds before debounced cross-file peer refresh runs.
    pub debounce_ms: u64,
    /// Skip cross-file peer refresh while the active buffer has syntax errors.
    pub skip_peers_on_syntax_error: bool,
}

impl Default for LspPolicyConfig {
    fn default() -> Self {
        Self {
            debounce_ms: DEFAULT_LSP_DEBOUNCE_MS,
            skip_peers_on_syntax_error: true,
        }
    }
}

/// Default cap for one rule on one broken file.
pub const DEFAULT_SANITY_MAX_PER_RULE_PER_FILE: usize = 50;
/// Default cap for all rules on one broken file.
pub const DEFAULT_SANITY_MAX_TOTAL_PER_FILE: usize = 250;
/// Default prefix for inline mute comments.
pub const DEFAULT_DISABLE_PREFIX: &str = "kiban-disable";
/// Default path for saved count ratchets.
pub const DEFAULT_SUPPRESSIONS_PATH: &str = ".kiban/suppressions.toml";
/// Default filename scanned in subdirectories for nested ignore rules.
pub const DEFAULT_NESTED_IGNORE_FILENAME: &str = ".kibanignore";
/// Default metadata comment tag keys recognized in nested ignore files.
pub const DEFAULT_NESTED_METADATA_KEYS: &[&str] = &["reason", "task", "on-unused"];

/// Validates a nested ignore filename (single file basename, no path
/// separators).
///
/// # Errors
///
/// Returns [`KibanError::InvalidSetting`] when `raw` is empty, `.`, `..`, or
/// contains path separators.
pub fn validate_nested_filename(raw: &str) -> Result<(), KibanError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed != raw
        || matches!(trimmed, "." | "..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err(KibanError::invalid_setting(
            "ignore.nested_filename",
            raw,
            "a single filename without path separators",
        ));
    }
    Ok(())
}

/// Validates and normalizes one nested ignore metadata comment key.
///
/// # Errors
///
/// Returns [`KibanError::InvalidSetting`] when `raw` is not an ASCII kebab- or
/// snake-case identifier starting with a letter.
pub fn validate_metadata_key(raw: &str) -> Result<String, KibanError> {
    let normalized = raw.trim().to_ascii_lowercase();
    let valid = normalized
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_lowercase)
        && normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !valid {
        return Err(KibanError::invalid_setting(
            "ignore.nested_metadata_keys",
            raw,
            "non-empty ASCII tag key starting with a letter (letters, digits, `-`, `_`)",
        ));
    }
    Ok(normalized)
}

/// Audit mode for unused ignores, missing reasons, and unused mutes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditLevel {
    /// Skip this audit check.
    #[serde(alias = "off")]
    Ignore,
    /// Report a warning and keep the check passing.
    #[default]
    #[serde(alias = "warning")]
    Warn,
    /// Report an error and fail `kiban check`.
    Error,
}

impl AuditLevel {
    /// Accepted Luau string literals for `AuditLevel`.
    pub const LUAU_LITERALS: &[&str] = &["ignore", "warn", "warning", "error"];

    /// Converts this audit level into the matching diagnostic [`Severity`].
    #[must_use]
    pub const fn to_severity(self) -> Severity {
        match self {
            Self::Ignore => Severity::Off,
            Self::Warn => Severity::Warn,
            Self::Error => Severity::Error,
        }
    }

    /// Parses an audit level string (`ignore`, `warn`, `warning`, or `error`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] when `raw` is not a recognized
    /// audit level.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "ignore" | "off" => Ok(Self::Ignore),
            "warn" | "warning" => Ok(Self::Warn),
            "error" => Ok(Self::Error),
            other => Err(KibanError::invalid_setting(
                "audit level",
                other,
                r#""ignore", "warn", or "error""#,
            )),
        }
    }
}

/// One entry in the ordered `ignore` list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IgnoreEntry {
    /// Ordered path globs. A leading `!` puts a path back in.
    pub paths: Vec<String>,
    /// Short note explaining why these paths are skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Optional task or issue ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Optional unused-entry audit level for this entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_unused: Option<AuditLevel>,
}

/// CLI overrides layered over [`IgnoreConfig`] nested ignore settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NestedIgnoreOverride {
    /// Explicit `--nested-ignore` (`Some(true)`) or `--no-nested-ignore`
    /// (`Some(false)`).
    pub enabled: Option<bool>,
    /// Explicit `--nested-ignore-file <NAME>`.
    pub filename: Option<String>,
    /// Explicit `--nested-ignore-max-depth <N>`.
    pub max_depth: Option<usize>,
}

/// Ordered ignore list, nested ignore settings, and audit levels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IgnoreConfig {
    /// Ignore entries checked from top to bottom.
    #[serde(default)]
    pub entries: Vec<IgnoreEntry>,
    /// Global audit mode when an ignore entry matches no files.
    #[serde(default)]
    pub on_unused_ignore: AuditLevel,
    /// Global audit mode when an ignore entry lacks a `reason`.
    #[serde(default)]
    pub on_missing_reason: AuditLevel,
    /// Enable walking per-folder nested ignore files (default `true`).
    #[serde(default = "default_nested_enabled")]
    pub nested_enabled: bool,
    /// Filename scanned in subfolders for nested ignore rules (default
    /// `".kibanignore"`).
    #[serde(default = "default_nested_filename")]
    pub nested_filename: String,
    /// Optional maximum directory depth below the repo root for nested ignore
    /// walking (`None` = unlimited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_nested_depth: Option<usize>,
    /// Optional override for unused-rule audits in nested ignore files
    /// (inherits `on_unused_ignore` when `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_on_unused: Option<AuditLevel>,
    /// Optional override for missing-reason audits in nested ignore files
    /// (inherits `on_missing_reason` when `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_on_missing_reason: Option<AuditLevel>,
    /// Comment tag keys recognized above nested ignore rule blocks (default
    /// `["reason", "task", "on-unused"]`).
    #[serde(default = "default_nested_metadata_keys")]
    pub nested_metadata_keys: Vec<String>,
}

const fn default_nested_enabled() -> bool {
    true
}

fn default_nested_filename() -> String {
    DEFAULT_NESTED_IGNORE_FILENAME.to_owned()
}

fn default_nested_metadata_keys() -> Vec<String> {
    DEFAULT_NESTED_METADATA_KEYS
        .iter()
        .map(|key| (*key).to_owned())
        .collect()
}

impl Default for IgnoreConfig {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            on_unused_ignore: AuditLevel::Warn,
            on_missing_reason: AuditLevel::Warn,
            nested_enabled: default_nested_enabled(),
            nested_filename: default_nested_filename(),
            max_nested_depth: None,
            nested_on_unused: None,
            nested_on_missing_reason: None,
            nested_metadata_keys: default_nested_metadata_keys(),
        }
    }
}

impl IgnoreConfig {
    /// Returns the effective unused-rule audit level for nested ignore files.
    #[must_use]
    pub const fn effective_nested_on_unused(&self) -> AuditLevel {
        match self.nested_on_unused {
            Some(level) => level,
            None => self.on_unused_ignore,
        }
    }

    /// Returns the effective missing-reason audit level for nested ignore
    /// files.
    #[must_use]
    pub const fn effective_nested_on_missing_reason(&self) -> AuditLevel {
        match self.nested_on_missing_reason {
            Some(level) => level,
            None => self.on_missing_reason,
        }
    }

    /// Applies CLI nested-ignore overrides on top of this configuration.
    pub fn apply_nested_override(&mut self, ov: &NestedIgnoreOverride) {
        if let Some(enabled) = ov.enabled {
            self.nested_enabled = enabled;
        }
        if let Some(filename) = &ov.filename {
            filename.clone_into(&mut self.nested_filename);
        }
        if let Some(max_depth) = ov.max_depth {
            self.max_nested_depth = Some(max_depth);
        }
    }
}

/// Inline mute settings shared across CLI, fix, and LSP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DisableConfig {
    /// Comment tag prefix (default `"kiban-disable"`).
    pub prefix: String,
    /// Audit mode when a tag mutes zero findings.
    pub on_unused_disable: AuditLevel,
    /// Audit mode when a tag omits `-- <reason>`.
    pub on_missing_reason: AuditLevel,
}

impl Default for DisableConfig {
    fn default() -> Self {
        Self {
            prefix: DEFAULT_DISABLE_PREFIX.to_owned(),
            on_unused_disable: AuditLevel::Warn,
            on_missing_reason: AuditLevel::Warn,
        }
    }
}

/// Per-rule and per-file circuit-breaker caps for files with syntax errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SanityConfig {
    /// Maximum hits emitted by one rule on one syntax-broken file (default
    /// `50`).
    pub max_per_rule_per_file: usize,
    /// Maximum total hits emitted across all rules on one syntax-broken file
    /// (default `250`).
    pub max_total_per_file: usize,
}

impl Default for SanityConfig {
    fn default() -> Self {
        Self {
            max_per_rule_per_file: DEFAULT_SANITY_MAX_PER_RULE_PER_FILE,
            max_total_per_file: DEFAULT_SANITY_MAX_TOTAL_PER_FILE,
        }
    }
}

/// Count-ratchet file settings (`.kiban/suppressions.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SuppressionsConfig {
    /// Path to the ratchet file, relative to the repo root.
    pub path: String,
    /// Fail `kiban check` when a saved count is higher than the live count.
    pub strict: bool,
}

impl Default for SuppressionsConfig {
    fn default() -> Self {
        Self {
            path: DEFAULT_SUPPRESSIONS_PATH.to_owned(),
            strict: true,
        }
    }
}
