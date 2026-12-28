//! Settings for call-site outlier checks and resource symmetry rules.

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use kiban_core::{define_overlay_struct, error::KibanError, plan::Severity};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::assets::DEFAULT_IGNORE_CALLEES_TOML;

/// Default minimum callers before outlier checks run on a symbol.
pub const DEFAULT_MIN_SITES: usize = 5;
/// Default dominant cluster share required to flag rare outliers.
pub const DEFAULT_DOMINANT_RATIO: f64 = 0.80;
/// Default max distance inside one cluster.
pub const DEFAULT_DISTANCE_THRESHOLD: f64 = 0.50;
/// Default cutoff for fast set-size pruning.
pub const DEFAULT_CARDINALITY_EPSILON: f64 = 1e-4;
/// Default min peer handlers for axis checks.
pub const DEFAULT_AXIS_MIN_PEERS: usize = 3;
/// Default min siblings for `n - 1` checks.
pub const DEFAULT_SIBLING_MIN_PEERS: usize = 3;
/// Default weight for peer name matches.
pub const DEFAULT_NAME_SIMILARITY_BOOST: f64 = 0.5;

/// User-defined resource extractor declared in `.kiban/init.luau`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomResourceRule {
    /// Tag prefix such as `"queue:"`, `"table:"`, or `"cache:"`.
    pub tag_prefix: String,
    /// Callee or method names that touch this resource.
    pub call_names: Vec<String>,
    /// Optional fixed resource suffix when calls omit a string key.
    pub default_name: Option<String>,
}

/// Default generic callee names excluded from `arch/drift/outlier-call`.
#[derive(Debug, Deserialize)]
struct DefaultIgnoreCalleesFile {
    callees: Vec<String>,
}

static DEFAULT_IGNORE_CALLEES: LazyLock<Vec<String>> = LazyLock::new(|| {
    toml::from_str::<DefaultIgnoreCalleesFile>(DEFAULT_IGNORE_CALLEES_TOML)
        .map_or_default(|parsed| parsed.callees)
});

/// Returns the default generic stdlib/collection callees skipped by
/// `arch/drift/outlier-call`.
#[must_use]
pub fn default_ignore_callees() -> Vec<String> {
    DEFAULT_IGNORE_CALLEES.clone()
}

define_overlay_struct! {
    /// Configurable thresholds and rules for intent-drift checks.
    pub struct DriftConfig / DriftOverlay {
        /// Master toggle for intent-drift checks.
        pub enabled: bool => bool = true,
        /// Include unit/integration test files in drift checks (`default = false`).
        pub include_tests: bool => bool = false,
        /// Include pure syntactic position tags (`USAGE:*`, non-`try` `CONTEXT:*`)
        /// in `arch/drift/outlier-call` (`default = false`, safety/guard tags only).
        pub include_usage_position: bool => bool = false,
        /// Callee names ignored by `arch/drift/outlier-call` (defaults loaded from
        /// `default_ignore_callees.toml`; set `{}` to disable).
        pub ignore_callees: Vec<String> => Vec<String> = default_ignore_callees(),
        /// Minimum callers before outlier checks run (`default = 5`).
        pub min_sites: usize => usize = DEFAULT_MIN_SITES,
        /// Minimum share held by the dominant cluster (`default = 0.80`).
        pub dominant_ratio: f64 => f64 = DEFAULT_DOMINANT_RATIO,
        /// Max distance inside one cluster (`default = 0.50`).
        pub distance_threshold: f64 => f64 = DEFAULT_DISTANCE_THRESHOLD,
        /// Small epsilon for fast set-size rejection (`default = 1e-4`).
        pub cardinality_epsilon: f64 => f64 = DEFAULT_CARDINALITY_EPSILON,
        /// Diagnostic severity (`default = warn`).
        pub severity: Severity => Severity = Severity::Warn,
        /// Min peer handlers before axis checks run (`default = 3`).
        pub axis_min_peers: usize => usize = DEFAULT_AXIS_MIN_PEERS,
        /// Min siblings for `n - 1` drift checks (`default = 3`).
        pub sibling_min_peers: usize => usize = DEFAULT_SIBLING_MIN_PEERS,
        /// Weight of peer name match in cluster score (`default = 0.5`).
        pub name_similarity_boost: f64 => f64 = DEFAULT_NAME_SIMILARITY_BOOST,
        /// Custom resource tag rules from `.kiban/init.luau`.
        pub custom_resources: Vec<CustomResourceRule> => Vec<CustomResourceRule> = Vec::new(),
    }
}

impl DriftConfig {
    /// Parses overrides from `configure "intent_drift" { ... }` over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when any override has an invalid value.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        Self::default().apply_json_override(val)
    }

    /// Layers a JSON override table over `self` and validates bounds.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when any override has an invalid value.
    pub fn apply_json_override(self, val: &Value) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::Plan(
                "`intent_drift` override must be a table".to_owned(),
            ));
        }
        let normalized = normalize_empty_luau_lists(val, &["ignore_callees", "custom_resources"]);
        let overlay: DriftOverlay = serde_json::from_value(normalized)
            .map_err(|err| KibanError::parse("intent_drift override", err))?;
        let cfg = self.with_overlay(overlay);
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        match self {
            cfg if cfg.min_sites < 2 => Err(KibanError::out_of_range(
                "intent_drift.min_sites",
                cfg.min_sites,
                "must be an integer >= 2",
            )),
            cfg if !cfg.dominant_ratio.is_finite()
                || cfg.dominant_ratio <= 0.5
                || cfg.dominant_ratio > 1.0 =>
            {
                Err(KibanError::out_of_range(
                    "intent_drift.dominant_ratio",
                    cfg.dominant_ratio,
                    "must be in (0.5, 1.0]",
                ))
            }
            cfg if !(0.0..=1.0).contains(&cfg.distance_threshold) => Err(KibanError::out_of_range(
                "intent_drift.distance_threshold",
                cfg.distance_threshold,
                "must be in [0.0, 1.0]",
            )),
            cfg if cfg.axis_min_peers < 2 => Err(KibanError::out_of_range(
                "intent_drift.axis_min_peers",
                cfg.axis_min_peers,
                "must be an integer >= 2",
            )),
            cfg if cfg.sibling_min_peers < 2 => Err(KibanError::out_of_range(
                "intent_drift.sibling_min_peers",
                cfg.sibling_min_peers,
                "must be an integer >= 2",
            )),
            _ => Ok(()),
        }
    }
}

/// Converts empty Luau tables (`{}`) on list fields into empty JSON arrays so
/// `ignore_callees = {}` and `custom_resources = {}` deserialize cleanly.
fn normalize_empty_luau_lists(val: &Value, list_fields: &[&str]) -> Value {
    let mut cloned = val.clone();
    if let Some(obj) = cloned.as_object_mut() {
        for &field in list_fields {
            if let Some(slot) = obj.get_mut(field)
                && slot.as_object().is_some_and(Map::is_empty)
            {
                *slot = Value::Array(Vec::new());
            }
        }
    }
    cloned
}
