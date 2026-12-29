//! Settings and defaults for the three-tier `duplicates` clone engine.

#[cfg(test)]
mod tests;

use bok::{Defaults, Partial, With};
use kiban_core::{
    error::KibanError,
    plan::{Severity, decode_json_override},
};
use serde::{Deserialize, Deserializer};
use serde_json::Value as JsonValue;

/// Rule ID emitted for duplicate code clones.
pub const DUPLICATES_RULE: &str = "duplicates";

/// Default minimum normalized tokens to warn on a repeated block.
pub const DEFAULT_WARN_TOKENS: usize = 24;
/// Default normalized tokens that fail even at two occurrences.
pub const DEFAULT_ERROR_TOKENS: usize = 55;
/// Default minimum source lines to warn on a repeated block.
pub const DEFAULT_WARN_LINES: usize = 5;
/// Default source lines that fail even at two occurrences.
pub const DEFAULT_ERROR_LINES: usize = 10;
/// Default minimum clone count to warn.
pub const DEFAULT_WARN_OCCURRENCES: usize = 2;
/// Default clone count that fails even for small clones.
pub const DEFAULT_ERROR_OCCURRENCES: usize = 3;
/// Default maximum inserted statements bridged by Tier-2 gapped chains.
pub const DEFAULT_MAX_GAP_STMTS: usize = 2;
/// Default maximum inserted lines bridged by Tier-2 gapped chains.
pub const DEFAULT_MAX_GAP_LINES: usize = 6;
/// Default minimum matched ratio for Tier-2 gapped chains.
pub const DEFAULT_MIN_GAP_SIMILARITY: f64 = 0.70;
/// Default minimum Jaccard or overlap similarity for Tier-3 near-miss clones.
pub const DEFAULT_TIER3_MIN_SIM: f64 = 0.75;
/// Default lower bound of the Tier-3 uncertain triage band.
pub const DEFAULT_UNCERTAIN_LOW: f64 = 0.65;
/// Default upper bound of the Tier-3 uncertain triage band.
pub const DEFAULT_UNCERTAIN_HIGH: f64 = 0.85;
/// Default minimum repeat ratio (`unique / total`) to pass boilerplate checks.
pub const DEFAULT_RNR_MIN: f64 = 0.30;
/// Default trimmed z-score cap for repetitive boilerplate units.
pub const DEFAULT_BOILERPLATE_Z_MAX: f64 = 2.5;
/// Default maximum postings bucket size for rarest-first Tier-3 indexing.
pub const DEFAULT_MAX_BUCKET_SIZE: usize = 256;
/// Default maximum multiset hashes retained per Tier-3 unit.
pub const DEFAULT_MAX_UNIT_TOKENS: usize = 4096;

/// Controls how local identifiers are hashed inside a clone fragment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IdentifierMode {
    /// Alpha-rename identifiers consistently per lexical space.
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

/// Five Scope-Partitioned Parameterized Syntax Tree (SPST) lexical spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "spaces"),
    partial(
        name = "SpaceConfigPatch",
        derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "explicit per-space boolean switches map one-to-one to the five SPST spaces"
)]
pub struct SpaceConfig {
    /// Rename local variables and parameter names.
    #[bok(partial(attr(serde(alias = "value"))))]
    pub locals: bool,
    /// Rename field and property accesses in their own space.
    pub member: bool,
    /// Rename loop, jump, and argument labels in their own space.
    pub label: bool,
    /// Rename type and generic parameter names in their own space.
    #[bok(partial(attr(serde(alias = "type"))))]
    pub type_names: bool,
    /// Rename recursive self-calls to the enclosing function or type.
    #[bok(partial(attr(serde(alias = "self"))))]
    pub self_name: bool,
}

/// Tunable language noise guards for clone extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "noise_guards"),
    partial(
        name = "NoiseGuardsPatch",
        derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent user-configurable noise guard switches"
)]
pub struct NoiseGuards {
    /// Give zero token weight to punctuation and delimiter leaves.
    pub zero_weight_delimiters: bool,
    /// Disable sibling statement windows inside class, struct, or trait bodies.
    pub skip_class_member_windows: bool,
    /// Skip bodyless Swift stored and protocol property declarations.
    pub skip_swift_stored_props: bool,
    /// Skip `.swiftinterface` generated header files.
    pub skip_swift_interfaces: bool,
    /// Skip constructor declarations.
    pub skip_constructors: bool,
    /// Skip docstrings and doc comments.
    pub skip_docstrings: bool,
}

/// Tunable weights that rank the best shared copy in each clone group.
#[derive(Debug, Clone, PartialEq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "canonical_weights"),
    partial(
        name = "CanonicalWeightsPatch",
        derive(Debug, Clone, PartialEq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
pub struct CanonicalWeights {
    /// Score bonus for public or exported declarations.
    pub exported: f64,
    /// Score bonus when a path contains a shared-module segment.
    pub shared_module: f64,
    /// Weight multiplied by `ln(1 + fan_in)` from the workspace index.
    pub fan_in: f64,
    /// Path segments counted as shared or core homes.
    pub shared_paths: Vec<String>,
}

impl CanonicalWeights {
    fn validate(&self) -> Result<(), KibanError> {
        for (key, value) in [
            ("exported", self.exported),
            ("shared_module", self.shared_module),
            ("fan_in", self.fan_in),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(KibanError::invalid_option(
                    DUPLICATES_RULE,
                    key,
                    "must be a non-negative number",
                ));
            }
        }
        Ok(())
    }
}

/// Raw options struct retained for Rust callers constructing configs in code.
#[derive(Debug, Default)]
pub struct DuplicateOptions {
    /// Minimum normalized tokens for a warning.
    pub warn_tokens: Option<usize>,
    /// Minimum normalized tokens that fail at two occurrences.
    pub error_tokens: Option<usize>,
    /// Minimum source lines for a warning.
    pub warn_lines: Option<usize>,
    /// Minimum source lines that fail at two occurrences.
    pub error_lines: Option<usize>,
    /// Minimum occurrences for a warning (at least 2).
    pub warn_occurrences: Option<usize>,
    /// Occurrences that fail even for small clones.
    pub error_occurrences: Option<usize>,
    /// Alpha-rename identifiers (`true` by default).
    pub normalize_identifiers: Option<bool>,
    /// Normalize literals (`true` by default).
    pub normalize_literals: Option<bool>,
    /// Skip test files and test modules (`true` by default).
    pub ignore_tests: Option<bool>,
    /// Repository-relative globs skipped by duplicate detection.
    pub exclude: Vec<String>,
}

/// Validated settings for the three-tier SPST clone detector.
#[derive(Debug, Clone, PartialEq, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "duplicates"),
    partial(
        name = "DuplicateConfigPatch",
        derive(Debug, Clone, PartialEq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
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
    #[bok(
        defaults(skip),
        partial(attr(serde(
            rename = "normalize_identifiers",
            default,
            deserialize_with = "deserialize_opt_identifier_mode"
        )))
    )]
    pub identifier_mode: IdentifierMode,
    /// Literal normalization mode.
    #[bok(
        defaults(skip),
        partial(attr(serde(
            rename = "normalize_literals",
            default,
            deserialize_with = "deserialize_opt_literal_mode"
        )))
    )]
    pub literal_mode: LiteralMode,
    /// Test file filtering mode.
    #[bok(
        defaults(skip),
        partial(attr(serde(
            rename = "ignore_tests",
            default,
            deserialize_with = "deserialize_opt_test_scope"
        )))
    )]
    pub test_scope: TestScope,
    /// Glob patterns excluded from clone checks.
    pub exclude: Vec<String>,
    /// Five SPST lexical spaces.
    #[bok(defaults(skip), with(nested), partial(nested = SpaceConfigPatch))]
    pub spaces: SpaceConfig,
    /// Keep function and method callee names exact by default.
    pub preserve_callees: bool,
    /// Commutative binary operators sorted by operand hash.
    pub commutative_ops: Vec<String>,
    /// Mirrored relational operator pairs `(canonical, mirror)`.
    #[bok(defaults(
        map = |pairs: Vec<[String; 2]>| pairs.into_iter().map(Into::into).collect()
    ))]
    pub relational_mirrors: Vec<(String, String)>,
    /// Language noise guards.
    #[bok(defaults(skip), with(nested), partial(nested = NoiseGuardsPatch))]
    pub noise_guards: NoiseGuards,
    /// Maximum statements bridged in Tier-2 gapped chains.
    pub max_gap_stmts: usize,
    /// Maximum lines bridged in Tier-2 gapped chains.
    pub max_gap_lines: usize,
    /// Minimum matched ratio for Tier-2 gapped chains.
    pub min_gap_similarity: f64,
    /// Enable Tier-3 near-miss and reordered unit checks.
    pub tier3_enabled: bool,
    /// Optional explicit severity override for Tier-3 near-miss clones.
    #[bok(defaults(skip))]
    pub tier3_severity: Option<Severity>,
    /// Minimum multiset similarity for Tier-3 near-miss clones.
    pub tier3_min_sim: f64,
    /// Lower and upper similarity bounds for Tier-3 tri-state triage.
    #[bok(defaults(map = |band: [f64; 2]| band.into()))]
    pub uncertain_band: (f64, f64),
    /// Minimum repeat ratio (`unique / total`) before boilerplate skip.
    pub rnr_min: f64,
    /// Maximum trimmed z-score before boilerplate skip.
    pub boilerplate_z_max: f64,
    /// Maximum bucket size in the rarest-first Tier-3 inverted index.
    pub max_bucket_size: usize,
    /// Maximum multiset hashes retained per Tier-3 unit.
    pub max_unit_tokens: usize,
    /// Weights for shared-copy ranking.
    #[bok(defaults(skip), with(nested), partial(nested = CanonicalWeightsPatch))]
    pub canonical_weights: CanonicalWeights,
}

impl DuplicateConfig {
    /// Validates and builds a [`DuplicateConfig`] from [`DuplicateOptions`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when any limit is below its floor or
    /// `error_* < warn_*`.
    pub fn from_options(opts: DuplicateOptions) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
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
        cfg.warn_tokens = warn_tokens;
        cfg.error_tokens = error_tokens;
        cfg.warn_lines = warn_lines;
        cfg.error_lines = error_lines;
        cfg.warn_occurrences = warn_occurrences;
        cfg.error_occurrences = error_occurrences;
        if let Some(norm_id) = opts.normalize_identifiers {
            cfg.identifier_mode =
                if norm_id { IdentifierMode::AlphaRename } else { IdentifierMode::Exact };
        }
        if let Some(norm_lit) = opts.normalize_literals {
            cfg.literal_mode = if norm_lit { LiteralMode::Normalize } else { LiteralMode::Exact };
        }
        if let Some(skip_tests) = opts.ignore_tests {
            cfg.test_scope =
                if skip_tests { TestScope::SkipTests } else { TestScope::IncludeTests };
        }
        cfg.exclude = opts.exclude;
        Ok(cfg)
    }

    /// Parses `configure "duplicates" { ... }` JSON with strict schema checks.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on unknown keys, wrong types, or invalid numeric
    /// ranges.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let obj = val.as_object().ok_or_else(|| {
            KibanError::invalid_option(DUPLICATES_RULE, "config", "must be a table")
        })?;
        if let Some(bad) = ["spaces", "noise_guards", "canonical_weights"]
            .into_iter()
            .find(|key| obj.get(*key).is_some_and(|entry| !entry.is_object()))
        {
            return Err(KibanError::parse(
                format!("{DUPLICATES_RULE} override"),
                format!("field `{bad}` must be a table"),
            ));
        }

        let patch: DuplicateConfigPatch = decode_json_override(DUPLICATES_RULE, val)?;
        let (warn_tokens, error_tokens) = resolve_pair(
            "warn_tokens",
            "error_tokens",
            patch.warn_tokens,
            patch.error_tokens,
            DEFAULT_WARN_TOKENS,
            DEFAULT_ERROR_TOKENS,
            1,
        )?;
        let (warn_lines, error_lines) = resolve_pair(
            "warn_lines",
            "error_lines",
            patch.warn_lines,
            patch.error_lines,
            DEFAULT_WARN_LINES,
            DEFAULT_ERROR_LINES,
            1,
        )?;
        let (warn_occurrences, error_occurrences) = resolve_pair(
            "warn_occurrences",
            "error_occurrences",
            patch.warn_occurrences,
            patch.error_occurrences,
            DEFAULT_WARN_OCCURRENCES,
            DEFAULT_ERROR_OCCURRENCES,
            2,
        )?;

        let mut cfg = Self::default().with_partial(patch);
        cfg.warn_tokens = warn_tokens;
        cfg.error_tokens = error_tokens;
        cfg.warn_lines = warn_lines;
        cfg.error_lines = error_lines;
        cfg.warn_occurrences = warn_occurrences;
        cfg.error_occurrences = error_occurrences;
        cfg.max_bucket_size = cfg.max_bucket_size.max(1);
        cfg.max_unit_tokens = cfg.max_unit_tokens.max(1);
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        for (key, value) in [
            ("min_gap_similarity", self.min_gap_similarity),
            ("tier3_min_sim", self.tier3_min_sim),
            ("rnr_min", self.rnr_min),
        ] {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(KibanError::invalid_option(
                    DUPLICATES_RULE,
                    key,
                    "must be a number in 0.0..=1.0",
                ));
            }
        }
        let (low, high) = self.uncertain_band;
        match self {
            cfg if !cfg.boilerplate_z_max.is_finite() || cfg.boilerplate_z_max < 0.0 => {
                Err(KibanError::invalid_option(
                    DUPLICATES_RULE,
                    "boilerplate_z_max",
                    "must be a non-negative number",
                ))
            }
            _ if !(low.is_finite()
                && high.is_finite()
                && (0.0..=1.0).contains(&low)
                && (low..=1.0).contains(&high)) =>
            {
                Err(KibanError::invalid_option(
                    DUPLICATES_RULE,
                    "uncertain_band",
                    "must satisfy 0.0 <= low <= high <= 1.0",
                ))
            }
            _ => self.canonical_weights.validate(),
        }
    }
}

fn deserialize_opt_identifier_mode<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<IdentifierMode>, D::Error> {
    Option::<bool>::deserialize(deserializer).map(|opt| {
        opt.map(
            |norm| {
                if norm { IdentifierMode::AlphaRename } else { IdentifierMode::Exact }
            },
        )
    })
}

fn deserialize_opt_literal_mode<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<LiteralMode>, D::Error> {
    Option::<bool>::deserialize(deserializer)
        .map(|opt| opt.map(|norm| if norm { LiteralMode::Normalize } else { LiteralMode::Exact }))
}

fn deserialize_opt_test_scope<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<TestScope>, D::Error> {
    Option::<bool>::deserialize(deserializer).map(|opt| {
        opt.map(
            |skip| {
                if skip { TestScope::SkipTests } else { TestScope::IncludeTests }
            },
        )
    })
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
    let check_floor = |key: &str, opt: Option<usize>| {
        opt.filter(|&val| val < min_value).map_or(Ok(()), |val| {
            Err(KibanError::out_of_range(
                format!("{DUPLICATES_RULE}.{key}"),
                val,
                format!("must be at least {min_value}"),
            ))
        })
    };
    check_floor(warn_key, warn_opt)?;
    check_floor(error_key, error_opt)?;

    let error =
        error_opt.unwrap_or_else(|| warn_opt.map_or(default_error, |w| default_error.max(w)));
    let warn = warn_opt.unwrap_or_else(|| default_warn.min(error));
    if error < warn {
        Err(KibanError::out_of_range(
            format!("{DUPLICATES_RULE}.{error_key}"),
            error,
            format!("must be at least {warn_key} ({warn})"),
        ))
    } else {
        Ok((warn, error))
    }
}
