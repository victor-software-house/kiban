//! Settings and defaults for the three-tier `duplicates` clone engine.

use kiban_core::error::KibanError;
use kiban_core::plan::Severity;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "explicit per-space boolean switches map one-to-one to the five SPST spaces"
)]
pub struct SpaceConfig {
    /// Rename local variables and parameter names.
    pub locals: bool,
    /// Rename field and property accesses in their own space.
    pub member: bool,
    /// Rename loop, jump, and argument labels in their own space.
    pub label: bool,
    /// Rename type and generic parameter names in their own space.
    pub type_names: bool,
    /// Rename recursive self-calls to the enclosing function or type.
    pub self_name: bool,
}

impl Default for SpaceConfig {
    fn default() -> Self {
        Self {
            locals: true,
            member: true,
            label: true,
            type_names: true,
            self_name: true,
        }
    }
}

/// Tunable language noise guards for clone extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl Default for NoiseGuards {
    fn default() -> Self {
        Self {
            zero_weight_delimiters: true,
            skip_class_member_windows: true,
            skip_swift_stored_props: true,
            skip_swift_interfaces: true,
            skip_constructors: false,
            skip_docstrings: true,
        }
    }
}

/// Tunable weights that rank the best shared copy in each clone group.
#[derive(Debug, Clone, PartialEq)]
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

impl Default for CanonicalWeights {
    fn default() -> Self {
        Self {
            exported: 3.0,
            shared_module: 2.0,
            fan_in: 1.5,
            shared_paths: vec![
                "core".to_owned(),
                "shared".to_owned(),
                "common".to_owned(),
                "lib".to_owned(),
            ],
        }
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
#[derive(Debug, Clone, PartialEq)]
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
    /// Five SPST lexical spaces.
    pub spaces: SpaceConfig,
    /// Keep function and method callee names exact by default.
    pub preserve_callees: bool,
    /// Commutative binary operators sorted by operand hash.
    pub commutative_ops: Vec<String>,
    /// Mirrored relational operator pairs `(canonical, mirror)`.
    pub relational_mirrors: Vec<(String, String)>,
    /// Language noise guards.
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
    pub tier3_severity: Option<Severity>,
    /// Minimum multiset similarity for Tier-3 near-miss clones.
    pub tier3_min_sim: f64,
    /// Lower and upper similarity bounds for Tier-3 tri-state triage.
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
    pub canonical_weights: CanonicalWeights,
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
            spaces: SpaceConfig::default(),
            preserve_callees: true,
            commutative_ops: default_commutative_ops(),
            relational_mirrors: default_relational_mirrors(),
            noise_guards: NoiseGuards::default(),
            max_gap_stmts: DEFAULT_MAX_GAP_STMTS,
            max_gap_lines: DEFAULT_MAX_GAP_LINES,
            min_gap_similarity: DEFAULT_MIN_GAP_SIMILARITY,
            tier3_enabled: true,
            tier3_severity: None,
            tier3_min_sim: DEFAULT_TIER3_MIN_SIM,
            uncertain_band: (DEFAULT_UNCERTAIN_LOW, DEFAULT_UNCERTAIN_HIGH),
            rnr_min: DEFAULT_RNR_MIN,
            boilerplate_z_max: DEFAULT_BOILERPLATE_Z_MAX,
            max_bucket_size: DEFAULT_MAX_BUCKET_SIZE,
            max_unit_tokens: DEFAULT_MAX_UNIT_TOKENS,
            canonical_weights: CanonicalWeights::default(),
        }
    }
}

fn default_commutative_ops() -> Vec<String> {
    ["+", "*", "==", "!=", "&", "|", "^", "&&", "||"]
        .iter()
        .map(|op| (*op).to_owned())
        .collect()
}

fn default_relational_mirrors() -> Vec<(String, String)> {
    vec![
        ("<".to_owned(), ">".to_owned()),
        ("<=".to_owned(), ">=".to_owned()),
    ]
}

impl DuplicateConfig {
    /// Validates and builds a [`DuplicateConfig`] from [`DuplicateOptions`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] when any limit is below its floor or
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

    /// Parses `configure "duplicates" { ... }` JSON directly with strict key
    /// checking and zero extra Serde monomorphization overhead.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] on unknown keys, wrong types, or invalid
    /// numeric ranges.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let Some(obj) = val.as_object() else {
            return Err(KibanError::Plan(format!(
                "{DUPLICATES_RULE}: config override must be a table"
            )));
        };

        let mut opts = DuplicateOptions::default();
        let mut cfg = Self::default();
        for (key, item) in obj {
            match key.as_str() {
                "warn_tokens" => opts.warn_tokens = Some(read_usize(key, item)?),
                "error_tokens" => opts.error_tokens = Some(read_usize(key, item)?),
                "warn_lines" => opts.warn_lines = Some(read_usize(key, item)?),
                "error_lines" => opts.error_lines = Some(read_usize(key, item)?),
                "warn_occurrences" => opts.warn_occurrences = Some(read_usize(key, item)?),
                "error_occurrences" => opts.error_occurrences = Some(read_usize(key, item)?),
                "normalize_identifiers" => opts.normalize_identifiers = Some(read_bool(key, item)?),
                "normalize_literals" => opts.normalize_literals = Some(read_bool(key, item)?),
                "ignore_tests" => opts.ignore_tests = Some(read_bool(key, item)?),
                "exclude" => opts.exclude = read_string_vec(key, item)?,
                "preserve_callees" => cfg.preserve_callees = read_bool(key, item)?,
                "spaces" => apply_spaces_override(&mut cfg.spaces, item)?,
                "commutative_ops" => cfg.commutative_ops = read_string_vec(key, item)?,
                "relational_mirrors" => {
                    cfg.relational_mirrors = read_pair_vec(key, item)?;
                }
                "noise_guards" => apply_noise_override(&mut cfg.noise_guards, item)?,
                "max_gap_stmts" => cfg.max_gap_stmts = read_usize(key, item)?,
                "max_gap_lines" => cfg.max_gap_lines = read_usize(key, item)?,
                "min_gap_similarity" => cfg.min_gap_similarity = read_unit_f64(key, item)?,
                "tier3_enabled" => cfg.tier3_enabled = read_bool(key, item)?,
                "tier3_severity" => {
                    let raw = item.as_str().ok_or_else(|| {
                        KibanError::Plan(format!(
                            r#"{DUPLICATES_RULE}: "tier3_severity" must be a string"#
                        ))
                    })?;
                    cfg.tier3_severity = Some(Severity::parse(raw)?);
                }
                "tier3_min_sim" => cfg.tier3_min_sim = read_unit_f64(key, item)?,
                "uncertain_band" => cfg.uncertain_band = read_band(key, item)?,
                "rnr_min" => cfg.rnr_min = read_unit_f64(key, item)?,
                "boilerplate_z_max" => cfg.boilerplate_z_max = read_nonneg_f64(key, item)?,
                "max_bucket_size" => cfg.max_bucket_size = read_usize(key, item)?.max(1),
                "max_unit_tokens" => cfg.max_unit_tokens = read_usize(key, item)?.max(1),
                "canonical_weights" => {
                    apply_canonical_override(&mut cfg.canonical_weights, item)?;
                }
                unknown => {
                    return Err(KibanError::Plan(format!(
                        "{DUPLICATES_RULE}: unknown field {unknown:?}"
                    )));
                }
            }
        }

        let base = Self::from_options(opts)?;
        cfg.warn_tokens = base.warn_tokens;
        cfg.error_tokens = base.error_tokens;
        cfg.warn_lines = base.warn_lines;
        cfg.error_lines = base.error_lines;
        cfg.warn_occurrences = base.warn_occurrences;
        cfg.error_occurrences = base.error_occurrences;
        cfg.identifier_mode = base.identifier_mode;
        cfg.literal_mode = base.literal_mode;
        cfg.test_scope = base.test_scope;
        cfg.exclude = base.exclude;
        Ok(cfg)
    }
}

fn apply_spaces_override(spaces: &mut SpaceConfig, val: &JsonValue) -> Result<(), KibanError> {
    let Some(obj) = val.as_object() else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: `spaces` must be a table"
        )));
    };
    for (k, v) in obj {
        match k.as_str() {
            "value" | "locals" => spaces.locals = read_bool(k, v)?,
            "member" => spaces.member = read_bool(k, v)?,
            "label" => spaces.label = read_bool(k, v)?,
            "type_names" | "type" => spaces.type_names = read_bool(k, v)?,
            "self_name" | "self" => spaces.self_name = read_bool(k, v)?,
            other => {
                return Err(KibanError::Plan(format!(
                    "{DUPLICATES_RULE}: unknown `spaces` key {other:?}"
                )));
            }
        }
    }
    Ok(())
}

fn apply_noise_override(guards: &mut NoiseGuards, val: &JsonValue) -> Result<(), KibanError> {
    let Some(obj) = val.as_object() else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: `noise_guards` must be a table"
        )));
    };
    for (k, v) in obj {
        match k.as_str() {
            "zero_weight_delimiters" => guards.zero_weight_delimiters = read_bool(k, v)?,
            "skip_class_member_windows" => guards.skip_class_member_windows = read_bool(k, v)?,
            "skip_swift_stored_props" => guards.skip_swift_stored_props = read_bool(k, v)?,
            "skip_swift_interfaces" => guards.skip_swift_interfaces = read_bool(k, v)?,
            "skip_constructors" => guards.skip_constructors = read_bool(k, v)?,
            "skip_docstrings" => guards.skip_docstrings = read_bool(k, v)?,
            other => {
                return Err(KibanError::Plan(format!(
                    "{DUPLICATES_RULE}: unknown `noise_guards` key {other:?}"
                )));
            }
        }
    }
    Ok(())
}

fn apply_canonical_override(
    weights: &mut CanonicalWeights,
    val: &JsonValue,
) -> Result<(), KibanError> {
    let Some(obj) = val.as_object() else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: `canonical_weights` must be a table"
        )));
    };
    for (k, v) in obj {
        match k.as_str() {
            "exported" => weights.exported = read_nonneg_f64(k, v)?,
            "shared_module" => weights.shared_module = read_nonneg_f64(k, v)?,
            "fan_in" => weights.fan_in = read_nonneg_f64(k, v)?,
            "shared_paths" => weights.shared_paths = read_string_vec(k, v)?,
            other => {
                return Err(KibanError::Plan(format!(
                    "{DUPLICATES_RULE}: unknown `canonical_weights` key {other:?}"
                )));
            }
        }
    }
    Ok(())
}

fn read_usize(key: &str, val: &JsonValue) -> Result<usize, KibanError> {
    val.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| {
            KibanError::Plan(format!(
                "{DUPLICATES_RULE}: {key:?} must be a non-negative integer"
            ))
        })
}

fn read_bool(key: &str, val: &JsonValue) -> Result<bool, KibanError> {
    val.as_bool()
        .ok_or_else(|| KibanError::Plan(format!("{DUPLICATES_RULE}: {key:?} must be a boolean")))
}

fn read_unit_f64(key: &str, val: &JsonValue) -> Result<f64, KibanError> {
    let parsed = val
        .as_f64()
        .filter(|n| n.is_finite() && (0.0..=1.0).contains(n));
    parsed.ok_or_else(|| {
        KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must be a number in 0.0..=1.0"
        ))
    })
}

fn read_nonneg_f64(key: &str, val: &JsonValue) -> Result<f64, KibanError> {
    let parsed = val.as_f64().filter(|n| n.is_finite() && *n >= 0.0);
    parsed.ok_or_else(|| {
        KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must be a non-negative number"
        ))
    })
}

fn read_string_vec(key: &str, val: &JsonValue) -> Result<Vec<String>, KibanError> {
    let Some(arr) = val.as_array() else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must be a list of strings"
        )));
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(text) = entry.as_str() else {
            return Err(KibanError::Plan(format!(
                "{DUPLICATES_RULE}: {key:?} entries must be strings"
            )));
        };
        out.push(text.to_owned());
    }
    Ok(out)
}

fn read_pair_vec(key: &str, val: &JsonValue) -> Result<Vec<(String, String)>, KibanError> {
    let Some(arr) = val.as_array() else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must be a list of two-string pairs"
        )));
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(pair) = entry.as_array() else {
            return Err(KibanError::Plan(format!(
                "{DUPLICATES_RULE}: {key:?} entries must be two-string pairs"
            )));
        };
        let (Some(a), Some(b)) = (
            pair.first().and_then(JsonValue::as_str),
            pair.get(1).and_then(JsonValue::as_str),
        ) else {
            return Err(KibanError::Plan(format!(
                "{DUPLICATES_RULE}: {key:?} entries must be two-string pairs"
            )));
        };
        out.push((a.to_owned(), b.to_owned()));
    }
    Ok(out)
}

fn read_band(key: &str, val: &JsonValue) -> Result<(f64, f64), KibanError> {
    let Some(arr) = val.as_array() else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must be a [low, high] pair"
        )));
    };
    let (Some(low), Some(high)) = (
        arr.first().and_then(JsonValue::as_f64),
        arr.get(1).and_then(JsonValue::as_f64),
    ) else {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must be a [low, high] pair"
        )));
    };
    if !low.is_finite() || !high.is_finite() || low < 0.0 || high > 1.0 || low > high {
        return Err(KibanError::Plan(format!(
            "{DUPLICATES_RULE}: {key:?} must satisfy 0.0 <= low <= high <= 1.0"
        )));
    }
    Ok((low, high))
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
