//! Settings for template sigils, backtrack caps, Luau hooks, and auto-parens.

#[cfg(test)]
mod tests;

use kiban_core::error::KibanError;
use kiban_core::plan::DEFAULT_FIX_MIN_CONFIDENCE;
use kiban_syntax::lang::Language;
use serde::Serialize;
use serde_json::Value as JsonValue;

/// Per-language sigil override for single and list slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SigilOverride {
    /// Target language key.
    pub lang: Language,
    /// Prefix for single slots (for example `"@"` in Bash).
    pub single: String,
    /// Prefix for list slots (for example `"@@@"` in Bash).
    pub variadic: String,
}

/// Bounds controlling one variadic list slot (`$$$ARGS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VariadicBounds {
    /// Minimum matched sibling nodes (default `0`).
    pub min_occurs: usize,
    /// Optional maximum matched sibling nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_occurs: Option<usize>,
    /// True when longer runs are tried before shorter runs.
    pub greedy: bool,
}

impl Default for VariadicBounds {
    fn default() -> Self {
        Self {
            min_occurs: 0,
            max_occurs: None,
            greedy: true,
        }
    }
}

/// Settings for `kiban-stm` template compilation, matching, and rewriting.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StmConfig {
    /// Default prefix for single metavariables (default `"$"`).
    pub single_sigil: String,
    /// Default prefix for variadic metavariables (default `"$$$"`).
    pub variadic_sigil: String,
    /// Optional per-language sigil overrides.
    pub per_lang_sigils: Vec<SigilOverride>,
    /// Maximum backtracking steps per variadic match attempt (default `256`).
    pub max_backtrack_steps: usize,
    /// Default greedy flag for list slots (default `true`).
    pub default_greedy: bool,
    /// Re-parse rendered rewrites and add parens on precedence shifts.
    pub auto_parenthesize: bool,
    /// CPU time limit in milliseconds for pure Luau template hooks (default
    /// `10`).
    pub luau_predicate_timeout_ms: u64,
    /// Minimum confidence required before writes apply (default `0.85`).
    pub min_confidence: f32,
}

impl Default for StmConfig {
    fn default() -> Self {
        Self {
            single_sigil: "$".to_owned(),
            variadic_sigil: "$$$".to_owned(),
            per_lang_sigils: Vec::new(),
            max_backtrack_steps: 256,
            default_greedy: true,
            auto_parenthesize: true,
            luau_predicate_timeout_ms: 10,
            min_confidence: DEFAULT_FIX_MIN_CONFIDENCE,
        }
    }
}

impl StmConfig {
    /// Resolves `(single_sigil, variadic_sigil)` for `lang`.
    #[must_use]
    pub fn sigils_for(&self, lang: Language) -> (&str, &str) {
        if let Some(entry) = self.per_lang_sigils.iter().find(|s| s.lang == lang) {
            return (&entry.single, &entry.variadic);
        }
        (&self.single_sigil, &self.variadic_sigil)
    }

    /// Applies a `configure "stm" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Plan`] for unknown fields or invalid values.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        let mut cfg = Self::default();
        let Some(obj) = val.as_object() else {
            return Err(KibanError::Plan(
                "stm override must be a table/object".to_owned(),
            ));
        };
        for (key, entry) in obj {
            match key.as_str() {
                "single_sigil" => {
                    cfg.single_sigil = require_non_empty_str(entry, "stm.single_sigil")?;
                }
                "variadic_sigil" => {
                    cfg.variadic_sigil = require_non_empty_str(entry, "stm.variadic_sigil")?;
                }
                "max_backtrack_steps" => {
                    cfg.max_backtrack_steps = require_pos_usize(entry, "stm.max_backtrack_steps")?;
                }
                "default_greedy" => {
                    cfg.default_greedy = require_bool(entry, "stm.default_greedy")?;
                }
                "auto_parenthesize" => {
                    cfg.auto_parenthesize = require_bool(entry, "stm.auto_parenthesize")?;
                }
                "luau_predicate_timeout_ms" => {
                    let ms = entry.as_u64().filter(|&v| v > 0).ok_or_else(|| {
                        KibanError::Plan(
                            "stm.luau_predicate_timeout_ms must be a positive integer".to_owned(),
                        )
                    })?;
                    cfg.luau_predicate_timeout_ms = ms;
                }
                "min_confidence" => {
                    let raw = entry.as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                        KibanError::Plan("stm.min_confidence must be a number".to_owned())
                    })?;
                    if !(0.0..=1.0).contains(&raw) {
                        return Err(KibanError::Plan(
                            "stm.min_confidence must lie in [0.0, 1.0]".to_owned(),
                        ));
                    }
                    let scaled = (raw * 10_000.0).round();
                    let bps = u16::try_from(format!("{scaled:.0}").parse::<u64>().unwrap_or(8500))
                        .unwrap_or(8500);
                    cfg.min_confidence = f32::from(bps) / 10_000.0;
                }
                "per_lang_sigils" => {
                    cfg.per_lang_sigils = parse_per_lang_sigils(entry)?;
                }
                other => {
                    return Err(KibanError::Plan(format!(
                        "unknown field {other:?} in stm configuration"
                    )));
                }
            }
        }
        Ok(cfg)
    }
}

fn parse_per_lang_sigils(val: &JsonValue) -> Result<Vec<SigilOverride>, KibanError> {
    let Some(obj) = val.as_object() else {
        return Err(KibanError::Plan(
            "stm.per_lang_sigils must be a map from language key to { single, variadic }"
                .to_owned(),
        ));
    };
    let mut out = Vec::with_capacity(obj.len());
    for (lang_key, spec) in obj {
        let lang = Language::from_key(lang_key).ok_or_else(|| {
            KibanError::Plan(format!(
                "unknown language {lang_key:?} in stm.per_lang_sigils"
            ))
        })?;
        let Some(sub) = spec.as_object() else {
            return Err(KibanError::Plan(format!(
                "stm.per_lang_sigils.{lang_key} must be a table"
            )));
        };
        let single = sub
            .get("single")
            .ok_or_else(|| {
                KibanError::Plan(format!(
                    "stm.per_lang_sigils.{lang_key} requires string `single`"
                ))
            })
            .and_then(|v| require_non_empty_str(v, "single"))?;
        let variadic = sub
            .get("variadic")
            .ok_or_else(|| {
                KibanError::Plan(format!(
                    "stm.per_lang_sigils.{lang_key} requires string `variadic`"
                ))
            })
            .and_then(|v| require_non_empty_str(v, "variadic"))?;
        out.push(SigilOverride {
            lang,
            single,
            variadic,
        });
    }
    Ok(out)
}

fn require_non_empty_str(val: &JsonValue, name: &str) -> Result<String, KibanError> {
    let text = val
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| KibanError::Plan(format!("{name} must be a non-empty string")))?;
    Ok(text.to_owned())
}

fn require_pos_usize(val: &JsonValue, name: &str) -> Result<usize, KibanError> {
    let raw = val
        .as_u64()
        .filter(|&v| v > 0)
        .ok_or_else(|| KibanError::Plan(format!("{name} must be a positive integer")))?;
    usize::try_from(raw)
        .map_err(|err| KibanError::Plan(format!("{name} exceeds platform integer bounds: {err}")))
}

fn require_bool(val: &JsonValue, name: &str) -> Result<bool, KibanError> {
    val.as_bool()
        .ok_or_else(|| KibanError::Plan(format!("{name} must be a boolean")))
}
