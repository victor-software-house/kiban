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

/// Ordered ignore list and audit levels.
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
}

impl Default for IgnoreConfig {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            on_unused_ignore: AuditLevel::Warn,
            on_missing_reason: AuditLevel::Warn,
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
