//! Settings for repo maps, symbol clashes, and preflight checks.

#[cfg(test)]
mod tests;

use kiban_core::error::KibanError;
use serde::Serialize;
use serde_json::Value as JsonValue;

/// Token counter mode for `--tokens` caps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenCounterMode {
    /// Approximate token count as `ceil(chars / 4)`.
    #[default]
    CharsDiv4,
    /// Approximate token count by splitting whitespace and punctuation runs.
    WordSymbol,
}

impl TokenCounterMode {
    /// Parses a token counter mode (`chars_div_4` or `word_symbol`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when `raw` is not recognized.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "chars_div_4" | "chars" => Ok(Self::CharsDiv4),
            "word_symbol" | "words" => Ok(Self::WordSymbol),
            other => Err(KibanError::invalid_setting(
                "map.token_mode",
                other,
                r#""chars_div_4" or "word_symbol""#,
            )),
        }
    }
}

/// Edge and node weights for `PageRank`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RankWeights {
    /// Boost for names passed to `--focus` or query args.
    pub mentioned: f64,
    /// Boost for multi-word names meeting `compound_min_len`.
    pub compound: f64,
    /// Scale for private or underscore names.
    pub private: f64,
    /// Scale for symbols defined in many files.
    pub overdefined: f64,
    /// Seed boost on active files.
    pub focus: f64,
    /// Boost for import edges over plain mentions.
    pub explicit_edge: f64,
}

impl Default for RankWeights {
    fn default() -> Self {
        Self {
            mentioned: 10.0,
            compound: 10.0,
            private: 0.1,
            overdefined: 0.1,
            focus: 50.0,
            explicit_edge: 2.0,
        }
    }
}

/// Settings for `PageRank` and skeleton maps.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MapConfig {
    /// Damping factor in `(0.0, 1.0)` (default `0.85`).
    pub damping: f64,
    /// L1 convergence stop threshold (default `1e-6`).
    pub epsilon: f64,
    /// Maximum power-iteration steps (default `50`).
    pub max_iters: usize,
    /// Default token cap when `--tokens` is omitted (default `2048`).
    pub default_tokens: usize,
    /// Token estimation mode (default `CharsDiv4`).
    pub token_mode: TokenCounterMode,
    /// Ranking edge and personalization multipliers.
    pub weights: RankWeights,
    /// Minimum identifier byte length for compound boosts (default `8`).
    pub compound_min_len: usize,
    /// Definer count above which `weights.overdefined` applies (default `5`).
    pub overdefined_max_definers: usize,
    /// Maximum entries shown in Shared Utility Hotspots (default `10`).
    pub hotspots_limit: usize,
    /// Minimum distinct calling files to qualify as a shared utility hotspot.
    pub hotspots_min_callers: usize,
}

impl Default for MapConfig {
    fn default() -> Self {
        Self {
            damping: 0.85,
            epsilon: 1e-6,
            max_iters: 50,
            default_tokens: 2048,
            token_mode: TokenCounterMode::CharsDiv4,
            weights: RankWeights::default(),
            compound_min_len: 8,
            overdefined_max_definers: 5,
            hotspots_limit: 10,
            hotspots_min_callers: 2,
        }
    }
}

impl MapConfig {
    /// Applies a `configure "map" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or out-of-range values.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "map",
                "config",
                "must be a table/object",
            ));
        };
        for (key, entry) in obj {
            match key.as_str() {
                "damping" => {
                    let v = require_f64(entry, "map", "damping")?;
                    if !(0.0 < v && v < 1.0) {
                        return Err(KibanError::out_of_range(
                            "map.damping",
                            v,
                            "must lie strictly between 0.0 and 1.0",
                        ));
                    }
                    cfg.damping = v;
                }
                "epsilon" => {
                    let v = require_f64(entry, "map", "epsilon")?;
                    if v <= 0.0 {
                        return Err(KibanError::out_of_range(
                            "map.epsilon",
                            v,
                            "must be positive",
                        ));
                    }
                    cfg.epsilon = v;
                }
                "max_iters" => cfg.max_iters = require_pos_usize(entry, "map", "max_iters")?,
                "default_tokens" => {
                    cfg.default_tokens = require_pos_usize(entry, "map", "default_tokens")?;
                }
                "token_mode" => {
                    let raw = entry.as_str().ok_or_else(|| {
                        KibanError::invalid_option("map", "token_mode", "must be a string")
                    })?;
                    cfg.token_mode = TokenCounterMode::parse(raw)?;
                }
                "compound_min_len" => {
                    cfg.compound_min_len = require_pos_usize(entry, "map", "compound_min_len")?;
                }
                "overdefined_max_definers" => {
                    cfg.overdefined_max_definers =
                        require_pos_usize(entry, "map", "overdefined_max_definers")?;
                }
                "hotspots_limit" => {
                    cfg.hotspots_limit = require_usize(entry, "map", "hotspots_limit")?;
                }
                "hotspots_min_callers" => {
                    cfg.hotspots_min_callers =
                        require_pos_usize(entry, "map", "hotspots_min_callers")?;
                }
                "weights" => parse_weights_override(entry, &mut cfg.weights)?,
                other => {
                    return Err(KibanError::unknown_option("map", other));
                }
            }
        }
        Ok(cfg)
    }
}

fn parse_weights_override(val: &JsonValue, weights: &mut RankWeights) -> Result<(), KibanError> {
    let Some(obj) = val.as_object() else {
        return Err(KibanError::invalid_option(
            "map",
            "weights",
            "must be a table/object",
        ));
    };
    for (key, entry) in obj {
        let num = require_f64(entry, "map.weights", key)?;
        if num < 0.0 {
            return Err(KibanError::out_of_range(
                format!("map.weights.{key}"),
                num,
                "must be non-negative",
            ));
        }
        match key.as_str() {
            "mentioned" => weights.mentioned = num,
            "compound" => weights.compound = num,
            "private" => weights.private = num,
            "overdefined" => weights.overdefined = num,
            "focus" => weights.focus = num,
            "explicit_edge" => weights.explicit_edge = num,
            other => {
                return Err(KibanError::unknown_option("map.weights", other));
            }
        }
    }
    Ok(())
}

/// Settings for cross-case symbol clash checks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CollisionConfig {
    /// Minimum blended similarity score in `[0.0, 1.0]` (default `0.72`).
    pub min_score: f64,
    /// Tunable prefixes or suffixes stripped during stem normalization.
    pub strip_affixes: Vec<String>,
    /// Common verbs and generic names suppressed unless paired with
    /// domain stems.
    pub stopwords: Vec<String>,
    /// Include test files in clash detection (default `false`).
    pub include_tests: bool,
    /// Explicitly allowed symbol names never flagged as clashes.
    pub allow: Vec<String>,
    /// Maximum Ukkonen fuzzy edit bound for candidate narrowing (default `2`).
    pub max_edits: usize,
    /// Minimum non-stopword stem count required to flag a pair (default `2`).
    pub min_stems: usize,
}

impl Default for CollisionConfig {
    fn default() -> Self {
        Self {
            min_score: 0.72,
            strip_affixes: default_affixes(),
            stopwords: default_stopwords(),
            include_tests: false,
            allow: Vec::new(),
            max_edits: 2,
            min_stems: 2,
        }
    }
}

impl CollisionConfig {
    /// Applies a `configure "collisions" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or invalid types.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "collisions",
                "config",
                "must be a table/object",
            ));
        };
        for (key, entry) in obj {
            match key.as_str() {
                "min_score" => {
                    let v = require_f64(entry, "collisions", "min_score")?;
                    if !(0.0..=1.0).contains(&v) {
                        return Err(KibanError::out_of_range(
                            "collisions.min_score",
                            v,
                            "must be in [0.0, 1.0]",
                        ));
                    }
                    cfg.min_score = v;
                }
                "strip_affixes" => {
                    cfg.strip_affixes = require_string_list(entry, "collisions", "strip_affixes")?;
                }
                "stopwords" => {
                    cfg.stopwords = require_string_list(entry, "collisions", "stopwords")?;
                }
                "include_tests" => {
                    cfg.include_tests = require_bool(entry, "collisions", "include_tests")?;
                }
                "allow" => cfg.allow = require_string_list(entry, "collisions", "allow")?,
                "max_edits" => cfg.max_edits = require_usize(entry, "collisions", "max_edits")?,
                "min_stems" => {
                    cfg.min_stems = require_pos_usize(entry, "collisions", "min_stems")?;
                }
                other => {
                    return Err(KibanError::unknown_option("collisions", other));
                }
            }
        }
        Ok(cfg)
    }
}

/// One module boundary rule checked on preflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeclaredBoundaryRule {
    /// Module or path prefix originating the dependency.
    pub from: String,
    /// Disallowed target module or path prefixes.
    pub deny: Vec<String>,
    /// Optional rationale shown in preflight warnings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Settings for `kiban preflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreflightConfig {
    /// Maximum clash or clone results returned per section (default `10`).
    pub max_results: usize,
    /// Warn on module/dir edges with zero prior edges in the repo (default
    /// `true`).
    pub observed_boundaries: bool,
    /// Maximum caller graph hops for blast-radius traversal (default `4`).
    pub blast_radius_max_depth: usize,
    /// Optional declared boundary rules checked ahead of edits.
    pub declared_boundaries: Vec<DeclaredBoundaryRule>,
}

impl Default for PreflightConfig {
    fn default() -> Self {
        Self {
            max_results: 10,
            observed_boundaries: true,
            blast_radius_max_depth: 4,
            declared_boundaries: Vec::new(),
        }
    }
}

impl PreflightConfig {
    /// Applies a `configure "preflight" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or invalid types.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "preflight",
                "config",
                "must be a table/object",
            ));
        };
        for (key, entry) in obj {
            match key.as_str() {
                "max_results" => {
                    cfg.max_results = require_pos_usize(entry, "preflight", "max_results")?;
                }
                "observed_boundaries" => {
                    cfg.observed_boundaries =
                        require_bool(entry, "preflight", "observed_boundaries")?;
                }
                "blast_radius_max_depth" => {
                    cfg.blast_radius_max_depth =
                        require_pos_usize(entry, "preflight", "blast_radius_max_depth")?;
                }
                "blast_radius" => {
                    let Some(sub) = entry.as_object() else {
                        return Err(KibanError::invalid_option(
                            "preflight",
                            "blast_radius",
                            "must be a table/object",
                        ));
                    };
                    for (sub_key, sub_val) in sub {
                        if sub_key == "max_depth" {
                            cfg.blast_radius_max_depth =
                                require_pos_usize(sub_val, "preflight.blast_radius", "max_depth")?;
                        } else {
                            return Err(KibanError::unknown_option(
                                "preflight.blast_radius",
                                sub_key,
                            ));
                        }
                    }
                }
                "declared_boundaries" => {
                    cfg.declared_boundaries = parse_declared_boundaries(entry)?;
                }
                other => {
                    return Err(KibanError::unknown_option("preflight", other));
                }
            }
        }
        Ok(cfg)
    }
}

fn parse_declared_boundaries(val: &JsonValue) -> Result<Vec<DeclaredBoundaryRule>, KibanError> {
    let Some(arr) = val.as_array() else {
        return Err(KibanError::invalid_option(
            "preflight",
            "declared_boundaries",
            "must be a list",
        ));
    };
    let mut rules = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            return Err(KibanError::invalid_option(
                "preflight",
                "declared_boundaries",
                "each entry must be a table",
            ));
        };
        let from = obj
            .get("from")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| {
                KibanError::invalid_option(
                    "preflight.declared_boundaries",
                    "from",
                    "requires string `from`",
                )
            })?
            .to_owned();
        let deny = obj
            .get("deny")
            .ok_or_else(|| {
                KibanError::invalid_option(
                    "preflight.declared_boundaries",
                    "deny",
                    "requires `deny` list",
                )
            })
            .and_then(|v| require_string_list(v, "preflight.declared_boundaries", "deny"))?;
        let reason = obj
            .get("reason")
            .and_then(JsonValue::as_str)
            .map(str::to_owned);
        rules.push(DeclaredBoundaryRule { from, deny, reason });
    }
    Ok(rules)
}

fn default_affixes() -> Vec<String> {
    [
        "is_", "get_", "set_", "to_", "from_", "has_", "_file", "_text", "_str", "_fn", "_impl",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn default_stopwords() -> Vec<String> {
    [
        "new", "default", "parse", "run", "build", "init", "from", "into", "get", "set", "check",
        "test", "main", "fmt", "len", "empty", "clone", "drop", "read", "write", "load", "save",
        "open", "close", "start", "stop", "next", "push", "pop", "add", "remove", "clear", "reset",
        "update", "handle", "process", "execute", "create", "delete", "find", "list", "show",
        "print", "render", "format", "encode", "decode", "apply", "resolve", "collect", "extract",
        "merge", "split", "filter", "sort", "map", "eval", "visit", "walk",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn require_f64(val: &JsonValue, section: &str, key: &str) -> Result<f64, KibanError> {
    val.as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| KibanError::invalid_option(section, key, "must be a finite number"))
}

fn require_usize(val: &JsonValue, section: &str, key: &str) -> Result<usize, KibanError> {
    let raw = val.as_u64().ok_or_else(|| {
        KibanError::invalid_option(section, key, "must be a non-negative integer")
    })?;
    usize::try_from(raw)
        .map_err(|err| KibanError::out_of_range(format!("{section}.{key}"), raw, err.to_string()))
}

fn require_pos_usize(val: &JsonValue, section: &str, key: &str) -> Result<usize, KibanError> {
    let parsed = require_usize(val, section, key)?;
    if parsed == 0 {
        Err(KibanError::out_of_range(
            format!("{section}.{key}"),
            parsed,
            "must be a positive integer",
        ))
    } else {
        Ok(parsed)
    }
}

fn require_bool(val: &JsonValue, section: &str, key: &str) -> Result<bool, KibanError> {
    val.as_bool()
        .ok_or_else(|| KibanError::invalid_option(section, key, "must be a boolean"))
}

fn require_string_list(
    val: &JsonValue,
    section: &str,
    key: &str,
) -> Result<Vec<String>, KibanError> {
    if let Some(single) = val.as_str() {
        return Ok(vec![single.to_owned()]);
    }
    let arr = val.as_array().ok_or_else(|| {
        KibanError::invalid_option(section, key, "must be a string or list of strings")
    })?;
    arr.iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| KibanError::invalid_option(section, key, "entries must be strings"))
        })
        .collect()
}
