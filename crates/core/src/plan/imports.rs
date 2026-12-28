//! Config types for import sorting and cycle-safe auto-import rank.

#[cfg(test)]
mod tests;

use std::{fmt, slice};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error as DeError, MapAccess, Visitor},
    ser::SerializeStruct,
};
use serde_json::{Map, Value};

use crate::{define_overlay_struct, error::KibanError};

/// Default min score needed when `sort_mode = "auto"`.
pub const DEFAULT_MIN_SORT_CONFIDENCE: f64 = 0.75;
/// Lowest valid `min_sort_confidence` value (`0.5`).
pub const MIN_SORT_CONFIDENCE_FLOOR: f64 = 0.5;
/// Highest valid `min_sort_confidence` value (`1.0`).
pub const MAX_SORT_CONFIDENCE_CEIL: f64 = 1.0;

/// Default bonus for explicit path globs.
pub const DEFAULT_RANK_WEIGHT_EXPLICIT: f64 = 1000.0;
/// Default penalty for a cyclic path when no clean path exists.
pub const DEFAULT_RANK_WEIGHT_CYCLE_PENALTY: f64 = 10_000.0;
/// Default bonus for `protected` public entry points.
pub const DEFAULT_RANK_WEIGHT_PROTECTED_ENTRYPOINT: f64 = 500.0;
/// Default bonus for direct files over barrels.
pub const DEFAULT_RANK_WEIGHT_DIRECT_MODULE: f64 = 100.0;
/// Default penalty per path step in relative imports.
pub const DEFAULT_RANK_WEIGHT_PATH_LENGTH: f64 = 1.0;

/// How to split leading imports into groups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportGroupStrategy {
    /// Keep blank-line groups apart and sort inside each group.
    #[default]
    PreserveBlankLines,
    /// Split imports by ordered `groups` rules.
    Rules,
}

impl ImportGroupStrategy {
    /// Valid Luau strings for `ImportGroupStrategy`.
    pub const LUAU_LITERALS: &[&str] = &["preserve_blank_lines", "rules"];

    /// Returns the snake-case name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PreserveBlankLines => "preserve_blank_lines",
            Self::Rules => "rules",
        }
    }

    /// Parses a group mode from Luau, CLI, or env text.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] if `raw` is not known.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "preserve_blank_lines" | "preserve-blank-lines" => Ok(Self::PreserveBlankLines),
            "rules" => Ok(Self::Rules),
            other => Err(KibanError::invalid_setting(
                "import_groups",
                other,
                r#""preserve_blank_lines" or "rules""#,
            )),
        }
    }
}

/// Sort order scored under `"auto"` or picked by hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportComparator {
    /// Case-sensitive byte order.
    LexSensitive,
    /// Case-insensitive order, with case tie-break.
    #[default]
    LexInsensitive,
    /// Natural order (`mod2` before `mod10`).
    Natural,
    /// Path depth order (short paths first).
    PathDepth,
}

impl ImportComparator {
    /// All four sort orders in default tie-break order.
    pub const ALL: [Self; 4] = [
        Self::LexInsensitive,
        Self::LexSensitive,
        Self::Natural,
        Self::PathDepth,
    ];

    /// Valid Luau strings for `ImportComparator`.
    pub const LUAU_LITERALS: &[&str] =
        &["lex_sensitive", "lex_insensitive", "natural", "path_depth"];

    /// Returns the snake-case name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LexSensitive => "lex_sensitive",
            Self::LexInsensitive => "lex_insensitive",
            Self::Natural => "natural",
            Self::PathDepth => "path_depth",
        }
    }

    /// Parses the name of a sort order.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] if `raw` is not known.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "lex_sensitive" | "lex-sensitive" => Ok(Self::LexSensitive),
            "lex_insensitive" | "lex-insensitive" => Ok(Self::LexInsensitive),
            "natural" => Ok(Self::Natural),
            "path_depth" | "path-depth" => Ok(Self::PathDepth),
            other => Err(KibanError::invalid_setting(
                "default_sort_mode",
                other,
                r#""lex_sensitive", "lex_insensitive", "natural", or "path_depth""#,
            )),
        }
    }
}

/// Top-level sort mode for each group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSortMode {
    /// Infer the file's order from pair scores.
    #[default]
    Auto,
    /// Case-sensitive byte order.
    LexSensitive,
    /// Case-insensitive order.
    LexInsensitive,
    /// Natural order.
    Natural,
    /// Path depth order.
    PathDepth,
    /// Keep current order without sorting.
    None,
}

impl ImportSortMode {
    /// Valid Luau strings for `ImportSortMode`.
    pub const LUAU_LITERALS: &[&str] = &[
        "auto",
        "lex_sensitive",
        "lex_insensitive",
        "natural",
        "path_depth",
        "none",
    ];

    /// Returns the snake-case name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::LexSensitive => "lex_sensitive",
            Self::LexInsensitive => "lex_insensitive",
            Self::Natural => "natural",
            Self::PathDepth => "path_depth",
            Self::None => "none",
        }
    }

    /// Parses a sort mode from Luau, CLI, or env text.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] if `raw` is not known.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "lex_sensitive" | "lex-sensitive" => Ok(Self::LexSensitive),
            "lex_insensitive" | "lex-insensitive" => Ok(Self::LexInsensitive),
            "natural" => Ok(Self::Natural),
            "path_depth" | "path-depth" => Ok(Self::PathDepth),
            "none" => Ok(Self::None),
            other => Err(KibanError::invalid_setting(
                "import_sort",
                other,
                r#""auto", "lex_sensitive", "lex_insensitive", "natural", "path_depth", or "none""#,
            )),
        }
    }
}

/// One group rule in `imports.organize.groups`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportGroupRule {
    /// One matcher token (`stdlib`, `external`, `workspace`, `relative`, or a
    /// glob).
    Matcher(String),
    /// Named group with one or more matcher tokens or globs.
    Named {
        /// Group label for docs and checks.
        name: String,
        /// Matcher tokens or globs in this group.
        patterns: Vec<String>,
    },
}

impl Serialize for ImportGroupRule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Matcher(token) => serializer.serialize_str(token),
            Self::Named { name, patterns } => {
                let mut state = serializer.serialize_struct("ImportGroupRule", 2)?;
                state.serialize_field("name", name)?;
                state.serialize_field("patterns", patterns)?;
                state.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for ImportGroupRule {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RuleVisitor;

        impl<'de> Visitor<'de> for RuleVisitor {
            type Value = ImportGroupRule;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a group matcher string or { name, patterns } table")
            }

            fn visit_str<E: DeError>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ImportGroupRule::Matcher(v.to_owned()))
            }

            fn visit_string<E: DeError>(self, v: String) -> Result<Self::Value, E> {
                Ok(ImportGroupRule::Matcher(v))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut name: Option<String> = None;
                let mut patterns: Option<Vec<String>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "name" => name = Some(map.next_value()?),
                        "patterns" => patterns = Some(map.next_value()?),
                        other => {
                            return Err(DeError::unknown_field(other, &["name", "patterns"]));
                        }
                    }
                }
                Ok(ImportGroupRule::Named {
                    name: name.ok_or_else(|| DeError::missing_field("name"))?,
                    patterns: patterns.ok_or_else(|| DeError::missing_field("patterns"))?,
                })
            }
        }

        deserializer.deserialize_any(RuleVisitor)
    }
}

impl ImportGroupRule {
    /// Returns the default group rules (`stdlib`, `external`, `workspace`,
    /// `relative`).
    #[must_use]
    pub fn default_groups() -> Vec<Self> {
        ["stdlib", "external", "workspace", "relative"]
            .into_iter()
            .map(|token| Self::Matcher(token.to_owned()))
            .collect()
    }

    /// Returns all matcher strings in this rule.
    #[must_use]
    pub fn matchers(&self) -> &[String] {
        match self {
            Self::Matcher(single) => slice::from_ref(single),
            Self::Named { name: _, patterns } => patterns.as_slice(),
        }
    }
}

define_overlay_struct! {
    /// Rank weights for cycle-safe auto-import scoring.
    pub struct AutoImportRankWeights / AutoImportRankWeightsOverride {
        /// Weight for `preferred_paths` and `avoided_paths` rules.
        pub explicit_rule: f64 => f64 = DEFAULT_RANK_WEIGHT_EXPLICIT,
        /// Penalty for cyclic paths when no clean path exists.
        pub cycle_penalty: f64 => f64 = DEFAULT_RANK_WEIGHT_CYCLE_PENALTY,
        /// Bonus for `protected` public entry points.
        pub protected_entrypoint: f64 => f64 = DEFAULT_RANK_WEIGHT_PROTECTED_ENTRYPOINT,
        /// Bonus for direct source files over barrels.
        pub direct_over_barrel: f64 => f64 = DEFAULT_RANK_WEIGHT_DIRECT_MODULE,
        /// Penalty per step in a relative path.
        pub path_depth_penalty: f64 => f64 = DEFAULT_RANK_WEIGHT_PATH_LENGTH,
    }
}

impl AutoImportRankWeights {
    /// Checks that each weight is finite and non-negative.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::OutOfRange`] if any weight is negative or NaN.
    pub fn validate(&self) -> Result<(), KibanError> {
        let fields = [
            (
                "imports.auto_import.rank_weights.explicit_rule",
                self.explicit_rule,
            ),
            (
                "imports.auto_import.rank_weights.cycle_penalty",
                self.cycle_penalty,
            ),
            (
                "imports.auto_import.rank_weights.protected_entrypoint",
                self.protected_entrypoint,
            ),
            (
                "imports.auto_import.rank_weights.direct_over_barrel",
                self.direct_over_barrel,
            ),
            (
                "imports.auto_import.rank_weights.path_depth_penalty",
                self.path_depth_penalty,
            ),
        ];
        for (name, val) in fields {
            if !val.is_finite() || val < 0.0 {
                return Err(KibanError::out_of_range(
                    name,
                    val,
                    "must be a finite non-negative number",
                ));
            }
        }
        Ok(())
    }
}

define_overlay_struct! {
    /// Auto-import rank settings (`imports.auto_import`).
    pub struct AutoImportConfig / AutoImportOverride {
        /// Prefer direct source files over barrels when `protected` allows both.
        pub prefer_direct_over_barrel: bool => bool = true,
        /// Use `kiban-arch` cycle checks to skip cyclic barrels.
        pub avoid_scc_cycles: bool => bool = true,
        /// Weights for the auto-import rank score.
        pub rank_weights: AutoImportRankWeights => AutoImportRankWeightsOverride =
            AutoImportRankWeights::default(),
        /// Path globs to prefer first.
        pub preferred_paths: Vec<String> => Vec<String> = Vec::new(),
        /// Path globs to avoid.
        pub avoided_paths: Vec<String> => Vec<String> = Vec::new(),
    }
}

impl AutoImportConfig {
    /// Checks nested auto-import fields.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] if any weight is out of range.
    pub fn validate(&self) -> Result<(), KibanError> {
        self.rank_weights.validate()
    }
}

define_overlay_struct! {
    /// Import sort settings (`imports.organize`).
    pub struct OrganizeImportsConfig / OrganizeImportsOverride {
        /// Turn on import sort in `kiban check`, `kiban fix`, and `kiban lsp`.
        pub enabled: bool => bool = false,
        /// Group mode (`preserve_blank_lines` or `rules`).
        pub group_strategy: ImportGroupStrategy => ImportGroupStrategy =
            ImportGroupStrategy::PreserveBlankLines,
        /// Ordered matcher rules used when `group_strategy = "rules"`.
        pub groups: Vec<ImportGroupRule> => Vec<ImportGroupRule> =
            ImportGroupRule::default_groups(),
        /// Sort mode (`auto`, a fixed order, or `none`).
        pub sort_mode: ImportSortMode => ImportSortMode = ImportSortMode::Auto,
        /// Fallback order when `"auto"` scores below `min_sort_confidence`.
        pub default_sort_mode: ImportComparator => ImportComparator =
            ImportComparator::LexInsensitive,
        /// Min score in `[0.5, 1.0]` needed under `sort_mode = "auto"`.
        pub min_sort_confidence: f64 => f64 = DEFAULT_MIN_SORT_CONFIDENCE,
        /// Tie-break order under `sort_mode = "auto"`.
        pub auto_sort_tiebreak: Vec<ImportComparator> => Vec<ImportComparator> =
            ImportComparator::ALL.to_vec(),
        /// Keep side-effect imports as fixed walls.
        pub side_effect_boundary: bool => bool = true,
        /// Merge duplicate imports from the same path in each group.
        pub merge_duplicates: bool => bool = true,
        /// Drop unused import names when true (`false` by default).
        pub remove_unused: bool => bool = false,
    }
}

impl OrganizeImportsConfig {
    /// Checks numeric bounds and tie-break rules.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::OutOfRange`] if `min_sort_confidence` is out of
    /// `[0.5, 1.0]` or `auto_sort_tiebreak` is empty.
    pub fn validate(&self) -> Result<(), KibanError> {
        let valid_conf = self.min_sort_confidence.is_finite()
            && (MIN_SORT_CONFIDENCE_FLOOR..=MAX_SORT_CONFIDENCE_CEIL)
                .contains(&self.min_sort_confidence);
        if !valid_conf {
            return Err(KibanError::out_of_range(
                "imports.organize.min_sort_confidence",
                self.min_sort_confidence,
                "must lie within [0.5, 1.0]",
            ));
        }
        if self.auto_sort_tiebreak.is_empty() {
            return Err(KibanError::invalid_option(
                "imports.organize",
                "auto_sort_tiebreak",
                "must include at least one comparator",
            ));
        }
        Ok(())
    }
}

define_overlay_struct! {
    /// Top-level `imports` config with `organize` and `auto_import`.
    pub struct ImportsConfig / ImportsOverride {
        /// Import sort settings.
        pub organize: OrganizeImportsConfig => OrganizeImportsOverride =
            OrganizeImportsConfig::default(),
        /// Auto-import rank settings.
        pub auto_import: AutoImportConfig => AutoImportOverride =
            AutoImportConfig::default(),
    }
}

impl ImportsOverride {
    /// Merges set fields from `other` into `self`.
    pub fn merge_from(&mut self, other: &Self) {
        self.organize = merge_opt_organize(self.organize.take(), other.organize.clone());
        self.auto_import =
            merge_opt_auto_import(self.auto_import.take(), other.auto_import.clone());
    }

    /// Parses JSON from `configure "organize_imports"` or `organize_imports {
    /// ... }`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Parse`] on unknown keys or bad types.
    pub fn from_flat_organize_json(val: &Value) -> Result<Self, KibanError> {
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_setting(
                "organize_imports",
                val.to_string(),
                "a table of organize-imports options",
            ));
        };
        if obj.contains_key("organize") {
            return serde_json::from_value::<Self>(val.clone())
                .map_err(|err| KibanError::parse("imports override", err));
        }
        let mut org_map: Map<String, Value> = obj.clone();
        let auto_import = org_map
            .remove("auto_import")
            .map(|sub| {
                serde_json::from_value::<AutoImportOverride>(sub)
                    .map_err(|err| KibanError::parse("imports.auto_import override", err))
            })
            .transpose()?;
        let organize = if org_map.is_empty() {
            None
        } else {
            Some(
                serde_json::from_value::<OrganizeImportsOverride>(Value::Object(org_map))
                    .map_err(|err| KibanError::parse("imports.organize override", err))?,
            )
        };
        Ok(Self {
            organize,
            auto_import,
        })
    }

    /// Resolves and checks a full [`ImportsConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] if any field is invalid.
    pub fn resolve(&self) -> Result<ImportsConfig, KibanError> {
        let cfg = ImportsConfig::default().with_overlay(self.clone());
        cfg.validate()?;
        Ok(cfg)
    }
}

impl ImportsConfig {
    /// Checks both `organize` and `auto_import`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] if any value is out of range.
    pub fn validate(&self) -> Result<(), KibanError> {
        self.organize.validate()?;
        self.auto_import.validate()
    }
}

fn merge_opt_organize(
    base: Option<OrganizeImportsOverride>,
    next: Option<OrganizeImportsOverride>,
) -> Option<OrganizeImportsOverride> {
    match (base, next) {
        (Some(a), Some(b)) => Some(a.compose(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn merge_opt_auto_import(
    base: Option<AutoImportOverride>,
    next: Option<AutoImportOverride>,
) -> Option<AutoImportOverride> {
    match (base, next) {
        (Some(a), Some(b)) => Some(AutoImportOverride {
            prefer_direct_over_barrel: b.prefer_direct_over_barrel.or(a.prefer_direct_over_barrel),
            avoid_scc_cycles: b.avoid_scc_cycles.or(a.avoid_scc_cycles),
            rank_weights: match (a.rank_weights, b.rank_weights) {
                (Some(w1), Some(w2)) => Some(w1.compose(w2)),
                (Some(w1), None) => Some(w1),
                (None, Some(w2)) => Some(w2),
                (None, None) => None,
            },
            preferred_paths: b.preferred_paths.or(a.preferred_paths),
            avoided_paths: b.avoided_paths.or(a.avoided_paths),
        }),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}
