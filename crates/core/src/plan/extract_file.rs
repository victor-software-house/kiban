//! Config types for `extract-to-file`.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::KibanError;

/// Controls if moved items are re-exported from the source file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReexportPolicy {
    /// Emit no re-exports in the source file.
    #[default]
    Never,
    /// Re-export moved items that were public.
    PublicOnly,
    /// Re-export all moved items from the source file.
    Always,
}

impl ReexportPolicy {
    /// Valid Luau and CLI names for [`ReexportPolicy`].
    pub const LUAU_LITERALS: &[&str] = &["never", "public_only", "always"];

    /// Parses `"never"`, `"public_only"`, or `"always"`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] on an unknown value.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "never" => Ok(Self::Never),
            "public_only" => Ok(Self::PublicOnly),
            "always" => Ok(Self::Always),
            other => Err(KibanError::invalid_setting(
                "reexport_at_origin",
                other,
                r#""never", "public_only", or "always""#,
            )),
        }
    }
}

/// Controls access widening for shared private items.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityPromotion {
    /// Widen private items as little as needed (`pub(super)`/`pub(crate)` or
    /// `export`).
    #[default]
    Minimal,
    /// Block moves that need wider access on private items.
    None,
}

impl VisibilityPromotion {
    /// Valid Luau and CLI names for [`VisibilityPromotion`].
    pub const LUAU_LITERALS: &[&str] = &["minimal", "none"];

    /// Parses `"minimal"` or `"none"`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] on an unknown value.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "minimal" => Ok(Self::Minimal),
            "none" => Ok(Self::None),
            other => Err(KibanError::invalid_setting(
                "visibility_promotion",
                other,
                r#""minimal" or "none""#,
            )),
        }
    }
}

/// Mode when a move breaks a layer rule or adds a cycle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryEnforcement {
    /// Block the move and list the broken rules.
    #[default]
    Error,
    /// Emit the edit plan with warnings.
    Warn,
    /// Skip layer and cycle checks.
    Ignore,
}

impl BoundaryEnforcement {
    /// Valid Luau and CLI names for [`BoundaryEnforcement`].
    pub const LUAU_LITERALS: &[&str] = &["error", "warn", "ignore"];

    /// Parses `"error"`, `"warn"`/`"warning"`, or `"ignore"`/`"off"`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] on an unknown value.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warn),
            "ignore" | "off" => Ok(Self::Ignore),
            other => Err(KibanError::invalid_setting(
                "enforce_boundaries",
                other,
                r#""error", "warn", or "ignore""#,
            )),
        }
    }
}

/// Default regex lists for top file headers, keyed by language (`"*"` fits
/// all).
#[must_use]
pub fn default_header_patterns() -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([
        (
            "*".to_owned(),
            vec![
                "^#!".to_owned(),
                "SPDX-License-Identifier".to_owned(),
                "(?i)\\bcopyright\\b".to_owned(),
                "(?i)\\blicense\\b".to_owned(),
            ],
        ),
        ("rust".to_owned(), vec!["^#!\\[".to_owned()]),
        (
            "go".to_owned(),
            vec!["^//go:build\\b".to_owned(), "^//\\s*\\+build\\b".to_owned()],
        ),
        (
            "typescript".to_owned(),
            vec![
                r#"^['"]use (strict|client|server)['"];?"#.to_owned(),
                r"^///\s*<reference\b".to_owned(),
                r"^//\s*@ts-".to_owned(),
            ],
        ),
        (
            "tsx".to_owned(),
            vec![
                r#"^['"]use (strict|client|server)['"];?"#.to_owned(),
                r"^///\s*<reference\b".to_owned(),
                r"^/\*\s*@jsx".to_owned(),
                r"^//\s*@ts-".to_owned(),
            ],
        ),
        (
            "luau".to_owned(),
            vec![r"^--!(strict|nonstrict|nocheck|native)\b".to_owned()],
        ),
        (
            "swift".to_owned(),
            vec![r"^//\s*swift-tools-version:".to_owned()],
        ),
        ("bash".to_owned(), vec![r"^set\s+-".to_owned()]),
    ])
}

/// Settings for `kiban refactor extract-file` and `kiban lsp` moves.
/// Loaded from `refactor.extract_to_file` in `.kiban/init.luau` and CLI flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractToFileConfig {
    /// Copy matching top headers (licenses, build tags, pragmas) to new files.
    pub preserve_headers: bool,
    /// Regex lists for file headers, keyed by language or `"*"`.
    pub header_patterns: BTreeMap<String, Vec<String>>,
    /// Origin re-export mode (`"never"`, `"public_only"`, or `"always"`).
    pub reexport_at_origin: ReexportPolicy,
    /// Access widening mode (`"minimal"` or `"none"`).
    pub visibility_promotion: VisibilityPromotion,
    /// Rewrite caller imports that point to moved symbols.
    pub update_callers: bool,
    /// Layer and cycle check mode.
    pub enforce_boundaries: BoundaryEnforcement,
    /// Allow moves into a target file that already exists.
    pub allow_existing_target: bool,
}

impl Default for ExtractToFileConfig {
    fn default() -> Self {
        Self {
            preserve_headers: true,
            header_patterns: default_header_patterns(),
            reexport_at_origin: ReexportPolicy::Never,
            visibility_promotion: VisibilityPromotion::Minimal,
            update_callers: true,
            enforce_boundaries: BoundaryEnforcement::Error,
            allow_existing_target: true,
        }
    }
}

impl ExtractToFileConfig {
    /// Returns active header regexes for `lang_key`, merging `"*"` and language
    /// entries.
    #[must_use]
    pub fn patterns_for_language(&self, lang_key: &str) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(shared) = self.header_patterns.get("*") {
            out.extend(shared.iter().map(String::as_str));
        }
        let lower = lang_key.to_ascii_lowercase();
        if lower != "*"
            && let Some(lang_pats) = self.header_patterns.get(&lower)
        {
            for pat in lang_pats {
                if !out.contains(&pat.as_str()) {
                    out.push(pat.as_str());
                }
            }
        }
        out
    }

    /// Applies one JSON table from `.kiban/init.luau` to `self`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on unknown keys, wrong types, or bad enum names.
    pub fn apply_json_override(&mut self, raw: &Value) -> Result<(), KibanError> {
        let obj = raw.as_object().ok_or_else(|| {
            KibanError::invalid_option("refactor.extract_to_file", "config", "must be a table")
        })?;
        for (key, val) in obj {
            match key.as_str() {
                "preserve_headers" => self.preserve_headers = parse_bool(val, key)?,
                "header_patterns" => apply_header_patterns(&mut self.header_patterns, val)?,
                "reexport_at_origin" => {
                    let s = parse_str(val, key)?;
                    self.reexport_at_origin = ReexportPolicy::parse(s)?;
                }
                "visibility_promotion" => {
                    let s = parse_str(val, key)?;
                    self.visibility_promotion = VisibilityPromotion::parse(s)?;
                }
                "update_callers" => self.update_callers = parse_bool(val, key)?,
                "enforce_boundaries" => {
                    let s = parse_str(val, key)?;
                    self.enforce_boundaries = BoundaryEnforcement::parse(s)?;
                }
                "allow_existing_target" => self.allow_existing_target = parse_bool(val, key)?,
                other => {
                    return Err(KibanError::unknown_option(
                        "refactor.extract_to_file",
                        other,
                    ));
                }
            }
        }
        Ok(())
    }
}

fn parse_bool(val: &Value, key: &str) -> Result<bool, KibanError> {
    val.as_bool().ok_or_else(|| {
        KibanError::invalid_option("refactor.extract_to_file", key, "must be a boolean")
    })
}

fn parse_str<'a>(val: &'a Value, key: &str) -> Result<&'a str, KibanError> {
    val.as_str().ok_or_else(|| {
        KibanError::invalid_option("refactor.extract_to_file", key, "must be a string")
    })
}

fn parse_string_list(val: &Value, key: &str) -> Result<Vec<String>, KibanError> {
    match val {
        Value::Array(items) => items
            .iter()
            .map(|entry| {
                entry.as_str().map(str::to_owned).ok_or_else(|| {
                    KibanError::invalid_option(
                        "refactor.extract_to_file",
                        key,
                        "every pattern must be a string",
                    )
                })
            })
            .collect(),
        Value::Object(map) if map.is_empty() => Ok(Vec::new()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            Err(KibanError::invalid_option(
                "refactor.extract_to_file",
                key,
                "must be a list of regex strings",
            ))
        }
    }
}

fn apply_header_patterns(
    target: &mut BTreeMap<String, Vec<String>>,
    val: &Value,
) -> Result<(), KibanError> {
    match val {
        Value::Array(_) => {
            let list = parse_string_list(val, "header_patterns")?;
            target.insert("*".to_owned(), list);
            Ok(())
        }
        Value::Object(map) => {
            for (lang, raw_list) in map {
                let list = parse_string_list(raw_list, &format!("header_patterns.{lang}"))?;
                target.insert(lang.to_ascii_lowercase(), list);
            }
            Ok(())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            Err(KibanError::invalid_option(
                "refactor.extract_to_file",
                "header_patterns",
                "must be a list of patterns or a map of language -> pattern list",
            ))
        }
    }
}
