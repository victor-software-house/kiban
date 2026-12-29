//! Settings for repo maps, symbol clashes, and preflight checks.

#[cfg(test)]
mod tests;

use std::fmt;

use bok::{Defaults, EnumStr, Partial, With};
use kiban_core::{error::KibanError, plan::decode_json_override};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error as DeError, SeqAccess, Visitor},
};
use serde_json::Value as JsonValue;

/// Token counter mode for `--tokens` caps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "snake_case", copy, serde)]
pub enum TokenCounterMode {
    /// Approximate token count as `ceil(chars / 4)`.
    #[default]
    #[bok(rename = "chars_div_4", alias = "chars")]
    CharsDiv4,
    /// Approximate token count by splitting whitespace and punctuation runs.
    #[bok(alias = "words")]
    WordSymbol,
}

impl TokenCounterMode {
    /// Parses a token counter mode (`chars_div_4` or `word_symbol`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when `raw` is not recognized.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        Self::parse_str(raw).ok_or_else(|| {
            KibanError::invalid_setting("map.token_mode", raw, r#""chars_div_4" or "word_symbol""#)
        })
    }
}

/// Edge and node weights for `PageRank`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "weights"),
    partial(
        name = "RankWeightsPatch",
        derive(Debug, Clone, Copy, PartialEq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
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

impl RankWeights {
    fn validate(&self) -> Result<(), KibanError> {
        for (key, value) in [
            ("mentioned", self.mentioned),
            ("compound", self.compound),
            ("private", self.private),
            ("overdefined", self.overdefined),
            ("focus", self.focus),
            ("explicit_edge", self.explicit_edge),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(KibanError::out_of_range(
                    format!("map.weights.{key}"),
                    value,
                    "must be non-negative",
                ));
            }
        }
        Ok(())
    }
}

/// Settings for `PageRank` and skeleton maps.
#[derive(Debug, Clone, PartialEq, Serialize, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "map"),
    partial(
        name = "MapConfigPatch",
        derive(Debug, Clone, PartialEq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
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
    #[bok(defaults(skip))]
    pub token_mode: TokenCounterMode,
    /// Ranking edge and personalization multipliers.
    #[bok(defaults(skip), with(nested), partial(nested = RankWeightsPatch))]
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

impl MapConfig {
    /// Applies a `configure "map" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or out-of-range values.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::invalid_option(
                "map",
                "config",
                "must be a table/object",
            ));
        }
        let patch: MapConfigPatch = decode_json_override("map", val)?;
        let cfg = Self::default().with_partial(patch);
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        match self {
            cfg if !(0.0 < cfg.damping && cfg.damping < 1.0) => Err(KibanError::out_of_range(
                "map.damping",
                cfg.damping,
                "must lie strictly between 0.0 and 1.0",
            )),
            cfg if !cfg.epsilon.is_finite() || cfg.epsilon <= 0.0 => Err(KibanError::out_of_range(
                "map.epsilon",
                cfg.epsilon,
                "must be positive",
            )),
            _ => {
                check_positive_usizes(
                    "map",
                    &[
                        ("max_iters", self.max_iters),
                        ("default_tokens", self.default_tokens),
                        ("compound_min_len", self.compound_min_len),
                        ("overdefined_max_definers", self.overdefined_max_definers),
                        ("hotspots_min_callers", self.hotspots_min_callers),
                    ],
                )?;
                self.weights.validate()
            }
        }
    }
}

/// Settings for cross-case symbol clash checks.
#[derive(Debug, Clone, PartialEq, Serialize, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "collisions"),
    partial(
        name = "CollisionConfigPatch",
        derive(Debug, Clone, PartialEq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
pub struct CollisionConfig {
    /// Minimum blended similarity score in `[0.0, 1.0]` (default `0.72`).
    pub min_score: f64,
    /// Tunable prefixes or suffixes stripped during stem normalization.
    #[bok(partial(attr(serde(
        default,
        deserialize_with = "deserialize_optional_string_or_vec"
    ))))]
    pub strip_affixes: Vec<String>,
    /// Common verbs and generic names suppressed unless paired with
    /// domain stems.
    #[bok(partial(attr(serde(
        default,
        deserialize_with = "deserialize_optional_string_or_vec"
    ))))]
    pub stopwords: Vec<String>,
    /// Include test files in clash detection (default `false`).
    pub include_tests: bool,
    /// Explicitly allowed symbol names never flagged as clashes.
    #[bok(partial(attr(serde(
        default,
        deserialize_with = "deserialize_optional_string_or_vec"
    ))))]
    pub allow: Vec<String>,
    /// Maximum Ukkonen fuzzy edit bound for candidate narrowing (default `2`).
    pub max_edits: usize,
    /// Minimum non-stopword stem count required to flag a pair (default `2`).
    pub min_stems: usize,
}

impl CollisionConfig {
    /// Applies a `configure "collisions" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or invalid types.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        if !val.is_object() {
            return Err(KibanError::invalid_option(
                "collisions",
                "config",
                "must be a table/object",
            ));
        }
        let patch: CollisionConfigPatch = decode_json_override("collisions", val)?;
        let cfg = Self::default().with_partial(patch);
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        match self {
            cfg if !cfg.min_score.is_finite() || !(0.0..=1.0).contains(&cfg.min_score) => {
                Err(KibanError::out_of_range(
                    "collisions.min_score",
                    cfg.min_score,
                    "must be in [0.0, 1.0]",
                ))
            }
            cfg if cfg.min_stems == 0 => Err(KibanError::out_of_range(
                "collisions.min_stems",
                cfg.min_stems,
                "must be a positive integer",
            )),
            _ => Ok(()),
        }
    }
}

/// One module boundary rule checked on preflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredBoundaryRule {
    /// Module or path prefix originating the dependency.
    pub from: String,
    /// Disallowed target module or path prefixes.
    #[serde(deserialize_with = "deserialize_string_or_vec")]
    pub deny: Vec<String>,
    /// Optional rationale shown in preflight warnings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Nested `blast_radius = { max_depth = N }` alias payload.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct BlastRadiusPatch {
    max_depth: Option<usize>,
}

/// Settings for `kiban preflight`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "preflight"),
    partial(
        name = "PreflightConfigPatch",
        derive(Debug, Clone, PartialEq, Eq, Deserialize),
        attr(serde(default, deny_unknown_fields))
    )
)]
pub struct PreflightConfig {
    /// Maximum clash or clone results returned per section (default `10`).
    pub max_results: usize,
    /// Warn on module/dir edges with zero prior edges in the repo (default
    /// `true`).
    pub observed_boundaries: bool,
    /// Maximum caller graph hops for blast-radius traversal (default `4`).
    pub blast_radius_max_depth: usize,
    /// Optional declared boundary rules checked ahead of edits.
    #[bok(defaults(skip))]
    pub declared_boundaries: Vec<DeclaredBoundaryRule>,
}

impl PreflightConfig {
    /// Applies a `configure "preflight" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or invalid types.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "preflight",
                "config",
                "must be a table/object",
            ));
        };
        let mut top = obj.clone();
        let blast_radius = top.remove("blast_radius");
        let patch: PreflightConfigPatch =
            decode_json_override("preflight", &JsonValue::Object(top))?;
        let has_flat_depth = patch.blast_radius_max_depth.is_some();
        let mut cfg = Self::default().with_partial(patch);
        if let Some(br_val) = blast_radius {
            if !br_val.is_object() {
                return Err(KibanError::invalid_option(
                    "preflight",
                    "blast_radius",
                    "must be a table/object",
                ));
            }
            let br_patch: BlastRadiusPatch =
                decode_json_override("preflight.blast_radius", &br_val)?;
            if let Some(depth) = br_patch.max_depth {
                if depth == 0 {
                    return Err(KibanError::out_of_range(
                        "preflight.blast_radius.max_depth",
                        depth,
                        "must be a positive integer",
                    ));
                }
                if !has_flat_depth {
                    cfg.blast_radius_max_depth = depth;
                }
            }
        }
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        check_positive_usizes(
            "preflight",
            &[
                ("max_results", self.max_results),
                ("blast_radius_max_depth", self.blast_radius_max_depth),
            ],
        )
    }
}

fn check_positive_usizes(section: &str, fields: &[(&str, usize)]) -> Result<(), KibanError> {
    for &(key, value) in fields {
        if value == 0 {
            return Err(KibanError::out_of_range(
                format!("{section}.{key}"),
                value,
                "must be a positive integer",
            ));
        }
    }
    Ok(())
}

fn deserialize_string_or_vec<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    struct StringOrVecVisitor;

    impl<'de> Visitor<'de> for StringOrVecVisitor {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a string or list of strings")
        }

        fn visit_str<E: DeError>(self, v: &str) -> Result<Self::Value, E> {
            Ok(vec![v.to_owned()])
        }

        fn visit_string<E: DeError>(self, v: String) -> Result<Self::Value, E> {
            Ok(vec![v])
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(item) = seq.next_element::<String>()? {
                out.push(item);
            }
            Ok(out)
        }
    }

    deserializer.deserialize_any(StringOrVecVisitor)
}

fn deserialize_optional_string_or_vec<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Wrapper(#[serde(deserialize_with = "deserialize_string_or_vec")] Vec<String>);

    Option::<Wrapper>::deserialize(deserializer).map(|opt| opt.map(|wrapper| wrapper.0))
}
