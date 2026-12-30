//! JSON parsing and checks for dynamic grammar settings.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{DynamicGrammarSpec, GrammarLibrarySpec, GrammarsConfig, GrammarsPatch};
use crate::{error::KibanError, plan::AuditLevel};

impl GrammarsPatch {
    /// Parses a partial `grammars` JSON table from config overrides.
    ///
    /// # Errors
    ///
    /// Fails on unknown fields, bad types, or invalid settings.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        let Some(obj) = val.as_object() else {
            return Err(KibanError::invalid_option(
                "grammars",
                "config",
                "must be a table",
            ));
        };
        let mut patch = Self::default();
        for (key, field_val) in obj {
            match key.as_str() {
                "search_paths" => {
                    patch.search_paths = Some(parse_luau_string_vec("grammars", key, field_val)?);
                }
                "dynamic" => {
                    patch.dynamic = Some(parse_dynamic_map(field_val)?);
                }
                "on_missing" => {
                    patch.on_missing = Some(parse_audit_level("grammars", key, field_val)?);
                }
                "on_abi_mismatch" => {
                    patch.on_abi_mismatch = Some(parse_audit_level("grammars", key, field_val)?);
                }
                "disable_dynamic" => {
                    patch.disable_dynamic = Some(field_val.as_bool().ok_or_else(|| {
                        KibanError::invalid_option("grammars", key, "must be a boolean")
                    })?);
                }
                other => {
                    return Err(KibanError::invalid_option(
                        "grammars",
                        other,
                        "unknown grammars option",
                    ));
                }
            }
        }
        let mut preview = GrammarsConfig::default();
        preview.apply_patch(patch.clone());
        preview.validate()?;
        Ok(patch)
    }
}

fn parse_dynamic_map(val: &Value) -> Result<BTreeMap<String, DynamicGrammarSpec>, KibanError> {
    let Some(map) = val.as_object() else {
        return Err(KibanError::invalid_option(
            "grammars",
            "dynamic",
            "must be a table keyed by language ID",
        ));
    };
    let mut out = BTreeMap::new();
    for (raw_id, entry) in map {
        let normalized = raw_id.trim().to_ascii_lowercase();
        validate_lang_id(&normalized)?;
        let obj = entry.as_object().ok_or_else(|| {
            KibanError::invalid_option("grammars.dynamic", &normalized, "must be a table")
        })?;
        let spec = parse_dynamic_spec(&normalized, obj)?;
        if out.insert(normalized.clone(), spec).is_some() {
            return Err(KibanError::duplicate_id("dynamic grammar", normalized));
        }
    }
    Ok(out)
}

fn parse_dynamic_spec(
    lang_id: &str,
    obj: &Map<String, Value>,
) -> Result<DynamicGrammarSpec, KibanError> {
    let section = format!("grammars.dynamic.{lang_id}");
    let mut library = None;
    let mut symbol = None;
    let mut extensions = Vec::new();
    let mut filenames = Vec::new();
    let mut sha256 = None;
    let mut statement_containers = Vec::new();
    let mut comment_prefixes = Vec::new();
    let mut delimiters = Vec::new();
    let mut ignored_nodes = Vec::new();
    let mut skipped_nodes = Vec::new();

    for (key, val) in obj {
        match key.as_str() {
            "library" => library = Some(parse_library_spec(&section, val)?),
            "symbol" => symbol = parse_opt_string(&section, key, val)?,
            "extensions" => extensions = parse_luau_string_vec(&section, key, val)?,
            "filenames" => filenames = parse_luau_string_vec(&section, key, val)?,
            "sha256" => sha256 = parse_opt_string(&section, key, val)?,
            "statement_containers" => {
                statement_containers = parse_luau_string_vec(&section, key, val)?;
            }
            "comment_prefixes" => comment_prefixes = parse_luau_string_vec(&section, key, val)?,
            "delimiter_kinds" => delimiters = parse_luau_string_vec(&section, key, val)?,
            "ignore_node_kinds" => ignored_nodes = parse_luau_string_vec(&section, key, val)?,
            "skip_node_kinds" => skipped_nodes = parse_luau_string_vec(&section, key, val)?,
            other => {
                return Err(KibanError::invalid_option(
                    &section,
                    other,
                    "unknown dynamic grammar option",
                ));
            }
        }
    }

    let library = library
        .ok_or_else(|| KibanError::invalid_option(&section, "library", "missing required field"))?;
    Ok(DynamicGrammarSpec {
        library,
        symbol,
        extensions,
        filenames,
        sha256,
        statement_containers,
        comment_prefixes,
        delimiters,
        ignored_nodes,
        skipped_nodes,
    })
}

fn parse_library_spec(section: &str, val: &Value) -> Result<GrammarLibrarySpec, KibanError> {
    match val {
        Value::String(raw) => Ok(GrammarLibrarySpec::Path(raw.clone())),
        Value::Object(map) => {
            let mut targets = BTreeMap::new();
            for (target, item) in map {
                let Some(path) = item.as_str() else {
                    return Err(KibanError::invalid_option(
                        section,
                        "library",
                        "target map values must be strings",
                    ));
                };
                targets.insert(target.clone(), path.to_owned());
            }
            Ok(GrammarLibrarySpec::Targets(targets))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
            Err(KibanError::invalid_option(
                section,
                "library",
                "must be a file path string or platform target map",
            ))
        }
    }
}

fn parse_opt_string(section: &str, key: &str, val: &Value) -> Result<Option<String>, KibanError> {
    match val {
        Value::Null => Ok(None),
        Value::String(raw) => Ok(Some(raw.clone())),
        Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            Err(KibanError::invalid_option(section, key, "must be a string"))
        }
    }
}

fn parse_luau_string_vec(section: &str, key: &str, val: &Value) -> Result<Vec<String>, KibanError> {
    match val {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str().map(ToOwned::to_owned).ok_or_else(|| {
                    KibanError::invalid_option(section, key, "entries must be strings")
                })
            })
            .collect(),
        Value::Object(map) if map.is_empty() => Ok(Vec::new()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            Err(KibanError::invalid_option(
                section,
                key,
                "must be a list of strings",
            ))
        }
    }
}

fn parse_audit_level(section: &str, key: &str, val: &Value) -> Result<AuditLevel, KibanError> {
    let Some(raw) = val.as_str() else {
        return Err(KibanError::invalid_option(
            section,
            key,
            "must be `ignore`, `warn`, or `error`",
        ));
    };
    AuditLevel::parse(raw)
}

pub(super) fn validate_lang_id(lang_id: &str) -> Result<(), KibanError> {
    let valid = lang_id
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_lowercase)
        && lang_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !valid {
        return Err(KibanError::invalid_setting(
            "grammars.dynamic.<lang_id>",
            lang_id,
            "lowercase ASCII identifier starting with a letter (letters, digits, `_`, `-`)",
        ));
    }
    Ok(())
}

pub(super) fn validate_sha256_hex(lang_id: &str, raw: &str) -> Result<(), KibanError> {
    let valid = raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid {
        return Err(KibanError::invalid_setting(
            format!("grammars.dynamic.{lang_id}.sha256"),
            raw,
            "64-character hexadecimal SHA-256 digest",
        ));
    }
    Ok(())
}

pub(super) fn validate_non_empty_entries(
    section: &str,
    key: &str,
    entries: &[String],
) -> Result<(), KibanError> {
    if entries.iter().any(|entry| entry.trim().is_empty()) {
        return Err(KibanError::invalid_option(
            section,
            key,
            "entries must be non-empty strings",
        ));
    }
    Ok(())
}
