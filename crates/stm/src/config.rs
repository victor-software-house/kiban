//! Settings for template sigils, backtrack caps, Luau hooks, and auto-parens.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use bok::{Defaults, Partial, With};
use kiban_core::{error::KibanError, plan::decode_json_override};
use kiban_syntax::{
    dynamic::{DynamicGrammarRegistry, LoadedDynamicGrammar},
    lang::{Language, LanguageId},
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

/// Per-language sigil override for single and list slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, With)]
#[serde(deny_unknown_fields)]
pub struct SigilOverride {
    /// Target language key (built-in or dynamic).
    #[serde(skip_deserializing, default = "placeholder_language")]
    pub lang: LanguageId,
    /// Prefix for single slots (for example `"@"` in Bash).
    pub single: String,
    /// Prefix for list slots (for example `"@@@"` in Bash).
    pub variadic: String,
}

fn placeholder_language() -> LanguageId {
    LanguageId::Dynamic(String::new())
}

/// Bounds controlling one variadic list slot (`$$$ARGS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Defaults, With)]
#[bok(defaults(file = "src/assets/defaults.toml", section = "variadic_bounds"))]
pub struct VariadicBounds {
    /// Minimum matched sibling nodes (default `0`).
    pub min_occurs: usize,
    /// Optional maximum matched sibling nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[bok(defaults(skip))]
    pub max_occurs: Option<usize>,
    /// True when longer runs are tried before shorter runs.
    pub greedy: bool,
}

/// Settings for `kiban-stm` template compilation, matching, and rewriting.
#[derive(Debug, Clone, PartialEq, Serialize, Defaults, Partial, With)]
#[bok(
    defaults(file = "src/assets/defaults.toml", section = "stm"),
    partial(
        name = "StmConfigPatch",
        derive(Debug, Clone, PartialEq, Deserialize),
        except(per_lang_sigils),
        attr(serde(default, deny_unknown_fields))
    )
)]
pub struct StmConfig {
    /// Default prefix for single metavariables (default `"$"`).
    pub single_sigil: String,
    /// Default prefix for variadic metavariables (default `"$$$"`).
    pub variadic_sigil: String,
    /// Optional per-language sigil overrides.
    #[bok(defaults(skip))]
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

impl StmConfig {
    /// Resolves `(single_sigil, variadic_sigil)` for `lang`.
    #[must_use]
    pub fn sigils_for(&self, lang: Language) -> (&str, &str) {
        self.sigils_for_id(&LanguageId::Builtin(lang))
    }

    /// Resolves `(single_sigil, variadic_sigil)` for a built-in or dynamic
    /// [`LanguageId`].
    #[must_use]
    pub fn sigils_for_id(&self, lang: &LanguageId) -> (&str, &str) {
        if let Some(entry) = self.per_lang_sigils.iter().find(|s| &s.lang == lang) {
            return (&entry.single, &entry.variadic);
        }
        (&self.single_sigil, &self.variadic_sigil)
    }

    /// Applies a `configure "stm" { ... }` JSON override over defaults.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or invalid values.
    pub fn from_json_override(val: &JsonValue) -> Result<Self, KibanError> {
        Self::from_json_override_with_registry(val, &DynamicGrammarRegistry::empty())
    }

    /// Applies a `configure "stm" { ... }` JSON override allowing dynamic
    /// language IDs present in `registry` inside `per_lang_sigils`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] for unknown fields or invalid values.
    pub fn from_json_override_with_registry(
        val: &JsonValue,
        registry: &DynamicGrammarRegistry,
    ) -> Result<Self, KibanError> {
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "stm",
                "override",
                "must be a table/object",
            ));
        };
        let mut top = obj.clone();
        let raw_sigils = top.remove("per_lang_sigils");
        let patch: StmConfigPatch = decode_json_override("stm", &JsonValue::Object(top))?;
        let mut cfg = Self::default().with_partial(patch);
        if let Some(sigils_val) = raw_sigils {
            cfg.per_lang_sigils = decode_per_lang_sigils(&sigils_val, registry)?;
        }
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), KibanError> {
        match self {
            cfg if cfg.single_sigil.is_empty() => Err(KibanError::invalid_option(
                "stm",
                "single_sigil",
                "must be a non-empty string",
            )),
            cfg if cfg.variadic_sigil.is_empty() => Err(KibanError::invalid_option(
                "stm",
                "variadic_sigil",
                "must be a non-empty string",
            )),
            cfg if cfg.max_backtrack_steps == 0 => Err(KibanError::invalid_option(
                "stm",
                "max_backtrack_steps",
                "must be a positive integer",
            )),
            cfg if cfg.luau_predicate_timeout_ms == 0 => Err(KibanError::invalid_option(
                "stm",
                "luau_predicate_timeout_ms",
                "must be a positive integer",
            )),
            cfg if !cfg.min_confidence.is_finite()
                || !(0.0..=1.0).contains(&cfg.min_confidence) =>
            {
                Err(KibanError::out_of_range(
                    "stm.min_confidence",
                    cfg.min_confidence,
                    "must lie in [0.0, 1.0]",
                ))
            }
            _ => Ok(()),
        }
    }
}

fn decode_per_lang_sigils(
    val: &JsonValue,
    registry: &DynamicGrammarRegistry,
) -> Result<Vec<SigilOverride>, KibanError> {
    if !val.is_object() {
        return Err(KibanError::invalid_option(
            "stm",
            "per_lang_sigils",
            "must be a map from language key to { single, variadic }",
        ));
    }
    let raw_map: BTreeMap<String, SigilOverride> =
        decode_json_override("stm.per_lang_sigils", val)?;
    let mut out = Vec::with_capacity(raw_map.len());
    for (lang_key, entry) in raw_map {
        let lang = Language::parse_str(&lang_key)
            .map(LanguageId::Builtin)
            .or_else(|| {
                registry
                    .get(&lang_key)
                    .map(LoadedDynamicGrammar::language_id)
            })
            .ok_or_else(|| KibanError::unknown_reference("language", lang_key.as_str()))?;
        match (entry.single.is_empty(), entry.variadic.is_empty()) {
            (true, _) => {
                return Err(KibanError::invalid_option(
                    "stm.per_lang_sigils",
                    "single",
                    "must be a non-empty string",
                ));
            }
            (_, true) => {
                return Err(KibanError::invalid_option(
                    "stm.per_lang_sigils",
                    "variadic",
                    "must be a non-empty string",
                ));
            }
            (false, false) => out.push(entry.with_lang(lang)),
        }
    }
    Ok(out)
}
