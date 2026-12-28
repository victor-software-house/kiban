//! Config types for git co-change checks, migration guards, and shallow
//! clones.

use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;

use super::{AuditLevel, Plan};
use crate::error::KibanError;

/// Default commit cap for co-change mining (`500`).
pub const DEFAULT_CO_CHANGE_WINDOW_COMMITS: usize = 500;
/// Default commit floor for full co-change coverage (`20`).
pub const DEFAULT_MIN_HISTORY_COMMITS: usize = 20;
/// Default file cap per commit to skip bulk sweeps (`30`).
pub const DEFAULT_MAX_FILES_PER_COMMIT: usize = 30;
/// Default shared commit floor before a partner alerts (`5`).
pub const DEFAULT_MIN_CO_CHANGE_COUNT: usize = 5;
/// Default `P(B | A)` ratio floor (`0.70`).
pub const DEFAULT_MIN_CO_CHANGE_CONFIDENCE: f64 = 0.70;
/// Default recent commit window for diff migration scans (`50`).
pub const DEFAULT_HEURISTIC_WINDOW_COMMITS: usize = 50;
/// Default swap count floor before diff scans flag stragglers (`3`).
pub const DEFAULT_MIN_MIGRATED_SITES: usize = 3;
/// Default cap on reported straggler sites per migration (`20`).
pub const DEFAULT_MAX_REMAINING_REPORT: usize = 20;
/// Default path glob for migration rules (`"**"`).
pub const DEFAULT_MIGRATION_SCOPE: &str = "**";

/// Coverage state of repo evidence for an audit run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    /// Full evidence within configured bounds.
    #[default]
    Complete,
    /// Parse errors or dynamic imports cut static coverage.
    DegradedStatic,
    /// Shallow clone or commit count below `min_history_commits`.
    DegradedHistory,
}

/// Tri-state CLI toggle for a history guard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GuardToggle {
    /// Use the setting from `.kiban/init.luau` or defaults.
    #[default]
    Inherit,
    /// Force the guard on via CLI flag or env var.
    ForceOn,
    /// Force the guard off via `--no-*` flag.
    ForceOff,
}

/// CLI overrides layered onto [`HistoryConfig`] after config load.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryCliOverrides {
    /// Override for `history.co_change.enabled`.
    pub co_change: GuardToggle,
    /// Override for `history.co_change.window_commits`.
    pub co_change_window: Option<usize>,
    /// Override for `history.migrations.enabled`.
    pub migration_guard: GuardToggle,
}

impl HistoryCliOverrides {
    /// Returns `true` when a CLI flag turns on a history guard.
    #[must_use]
    pub const fn enables_any(self) -> bool {
        matches!(self.co_change, GuardToggle::ForceOn)
            || matches!(self.migration_guard, GuardToggle::ForceOn)
    }
}

/// Exempt file pair skipped by co-change partner checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoChangeAllowPair {
    /// First repo-relative path or glob.
    pub a: String,
    /// Second repo-relative path or glob.
    pub b: String,
    /// Optional note explaining the exemption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Settings for git co-change checks (`history.co_change`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CoChangeConfig {
    /// Turn on co-change checks on diff runs (default `false`).
    pub enabled: bool,
    /// Alert level (`warn`, `error`, or `ignore`; default `warn`).
    pub severity: AuditLevel,
    /// Max non-merge commits read from local git (default `500`).
    pub window_commits: usize,
    /// Min commits needed for full coverage (default `20`).
    pub min_history_commits: usize,
    /// Skip commits over this file cap (default `30`).
    pub max_files_per_commit: usize,
    /// Min shared commits before a partner alerts (default `5`).
    pub min_co_change_count: usize,
    /// Min ratio `P(B | A)` in `(0.0, 1.0]` (default `0.70`).
    pub min_confidence: f64,
    /// Optional decay half-life in commits (default `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decay_half_life_commits: Option<usize>,
    /// Globs skipped during pairing (such as lockfiles).
    #[serde(default, deserialize_with = "deserialize_luau_vec")]
    pub ignore_paths: Vec<String>,
    /// File pairs skipped by missing-partner checks.
    #[serde(default, deserialize_with = "deserialize_luau_vec")]
    pub allow_pairs: Vec<CoChangeAllowPair>,
}

impl Default for CoChangeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            severity: AuditLevel::Warn,
            window_commits: DEFAULT_CO_CHANGE_WINDOW_COMMITS,
            min_history_commits: DEFAULT_MIN_HISTORY_COMMITS,
            max_files_per_commit: DEFAULT_MAX_FILES_PER_COMMIT,
            min_co_change_count: DEFAULT_MIN_CO_CHANGE_COUNT,
            min_confidence: DEFAULT_MIN_CO_CHANGE_CONFIDENCE,
            decay_half_life_commits: None,
            ignore_paths: Vec::new(),
            allow_pairs: Vec::new(),
        }
    }
}

/// One symbol migration rule (`from` -> `to`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationRule {
    /// Old symbol name being phased out.
    pub from: String,
    /// New symbol name callers should use.
    pub to: String,
    /// Max allowed leftover call or import sites (default `0`).
    #[serde(default)]
    pub allow_remaining: usize,
    /// Path glob limiting where this rule runs (default `"**"`).
    #[serde(default = "default_migration_scope")]
    pub scope: String,
    /// Optional note shown in reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn default_migration_scope() -> String {
    DEFAULT_MIGRATION_SCOPE.to_owned()
}

/// Settings for rule-based and diff-based migration guards
/// (`history.migrations`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MigrationGuardConfig {
    /// Turn on migration guards (default `false`).
    pub enabled: bool,
    /// Alert level (`warn`, `error`, or `ignore`; default `warn`).
    pub severity: AuditLevel,
    /// Explicit `from -> to` migration rules.
    #[serde(default, deserialize_with = "deserialize_luau_vec")]
    pub rules: Vec<MigrationRule>,
    /// Turn on diff and recent-history swap scans (default `false`).
    pub heuristic_enabled: bool,
    /// Recent commit count scanned by diff mode (default `50`).
    pub heuristic_window_commits: usize,
    /// Min swapped call sites before diff mode alerts (default `3`).
    pub min_migrated_sites: usize,
    /// Max straggler sites reported per migration (default `20`).
    pub max_remaining_report: usize,
}

impl Default for MigrationGuardConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            severity: AuditLevel::Warn,
            rules: Vec::new(),
            heuristic_enabled: false,
            heuristic_window_commits: DEFAULT_HEURISTIC_WINDOW_COMMITS,
            min_migrated_sites: DEFAULT_MIN_MIGRATED_SITES,
            max_remaining_report: DEFAULT_MAX_REMAINING_REPORT,
        }
    }
}

/// Top-level `configure "history" { ... }` settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    /// Git co-change partner check settings.
    pub co_change: CoChangeConfig,
    /// Migration guard settings.
    pub migrations: MigrationGuardConfig,
    /// Alert level for shallow clones or short histories (default `warn`).
    pub on_shallow_history: AuditLevel,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            co_change: CoChangeConfig::default(),
            migrations: MigrationGuardConfig::default(),
            on_shallow_history: AuditLevel::Warn,
        }
    }
}

impl HistoryConfig {
    /// Loads `HistoryConfig` from `configure "history" { ... }` in `plan`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when the override table has unknown fields, bad
    /// types, or out-of-range thresholds.
    pub fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let Some(val) = plan.overrides.get("history") else {
            return Ok(Self::default());
        };
        Self::from_json_override(val)
    }

    /// Parses and validates a `configure "history" { ... }` JSON table over
    /// defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when the table has unknown keys, bad types, or
    /// out-of-range thresholds.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::invalid_option(
                "history",
                "override",
                "must be a table",
            ));
        }
        let cfg: Self = serde_json::from_value(val.clone())
            .map_err(|err| KibanError::parse("history override", err))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Applies CLI flag overrides on top of config values and re-validates
    /// bounds.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::OutOfRange`] when `--co-change-window` is `0`.
    pub fn apply_cli_overrides(&mut self, cli: HistoryCliOverrides) -> Result<(), KibanError> {
        match cli.co_change {
            GuardToggle::ForceOn => self.co_change.enabled = true,
            GuardToggle::ForceOff => self.co_change.enabled = false,
            GuardToggle::Inherit => {}
        }
        if let Some(window) = cli.co_change_window {
            self.co_change.window_commits = window;
        }
        match cli.migration_guard {
            GuardToggle::ForceOn => self.migrations.enabled = true,
            GuardToggle::ForceOff => self.migrations.enabled = false,
            GuardToggle::Inherit => {}
        }
        self.validate()
    }

    /// Returns `true` when either co-change or migration guards are active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.co_change.enabled || self.migrations.enabled
    }

    /// Validates every numeric threshold and non-empty rule field.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::OutOfRange`] or [`KibanError::InvalidOption`] on
    /// invalid values.
    pub fn validate(&self) -> Result<(), KibanError> {
        let cc = &self.co_change;
        let mg = &self.migrations;
        for (field, actual, valid, constraint) in [
            (
                "history.co_change.window_commits",
                cc.window_commits,
                cc.window_commits >= 1,
                "must be an integer >= 1",
            ),
            (
                "history.co_change.min_history_commits",
                cc.min_history_commits,
                cc.min_history_commits >= 1,
                "must be an integer >= 1",
            ),
            (
                "history.co_change.max_files_per_commit",
                cc.max_files_per_commit,
                cc.max_files_per_commit >= 1,
                "must be an integer >= 1",
            ),
            (
                "history.co_change.min_co_change_count",
                cc.min_co_change_count,
                cc.min_co_change_count >= 1,
                "must be an integer >= 1",
            ),
            (
                "history.migrations.heuristic_window_commits",
                mg.heuristic_window_commits,
                mg.heuristic_window_commits >= 1,
                "must be an integer >= 1",
            ),
            (
                "history.migrations.min_migrated_sites",
                mg.min_migrated_sites,
                mg.min_migrated_sites >= 1,
                "must be an integer >= 1",
            ),
            (
                "history.migrations.max_remaining_report",
                mg.max_remaining_report,
                mg.max_remaining_report >= 1,
                "must be an integer >= 1",
            ),
        ] {
            if !valid {
                return Err(KibanError::out_of_range(field, actual, constraint));
            }
        }

        if !cc.min_confidence.is_finite() || cc.min_confidence <= 0.0 || cc.min_confidence > 1.0 {
            return Err(KibanError::out_of_range(
                "history.co_change.min_confidence",
                cc.min_confidence,
                "must be in (0.0, 1.0]",
            ));
        }

        if let Some(half_life) = cc.decay_half_life_commits
            && half_life == 0
        {
            return Err(KibanError::out_of_range(
                "history.co_change.decay_half_life_commits",
                half_life,
                "must be an integer >= 1",
            ));
        }

        for pair in &cc.allow_pairs {
            if pair.a.trim().is_empty() || pair.b.trim().is_empty() {
                return Err(KibanError::invalid_option(
                    "history.co_change",
                    "allow_pairs",
                    "each pair must set non-empty `a` and `b` paths",
                ));
            }
        }

        for rule in &mg.rules {
            if rule.from.trim().is_empty()
                || rule.to.trim().is_empty()
                || rule.scope.trim().is_empty()
            {
                return Err(KibanError::invalid_option(
                    "history.migrations",
                    "rules",
                    "each rule must set non-empty `from`, `to`, and `scope`",
                ));
            }
        }

        Ok(())
    }
}

fn deserialize_luau_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct LuauVecVisitor<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for LuauVecVisitor<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a sequence or empty Luau table")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(entry) = seq.next_element()? {
                items.push(entry);
            }
            Ok(items)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            if let Some((key, _)) = map.next_entry::<String, IgnoredAny>()? {
                return Err(DeError::custom(format!(
                    "expected list, found table with key `{key}`"
                )));
            }
            Ok(Vec::new())
        }
    }

    deserializer.deserialize_any(LuauVecVisitor(PhantomData))
}
