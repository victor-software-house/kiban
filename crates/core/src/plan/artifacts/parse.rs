//! JSON parsing for `ArtifactsLayer` and compiler log specs.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{ArtifactsLayer, CompilerJsonFormat, CompilerJsonMapping, CompilerJsonSpec};
use crate::{
    error::KibanError,
    plan::{AuditLevel, Severity},
};

impl ArtifactsLayer {
    /// Parses an [`ArtifactsLayer`] from a JSON table, keeping explicit keys.
    ///
    /// # Errors
    ///
    /// Fails on unknown keys or bad field values.
    pub fn from_json(val: &Value) -> Result<Self, KibanError> {
        let map = val
            .as_object()
            .ok_or_else(|| KibanError::parse("artifacts override", "expected a table"))?;
        let mut layer = Self::default();
        for (key, entry) in map {
            match key.as_str() {
                "scip" => layer.scip = parse_json_str_list("artifacts.scip", entry)?,
                "lookup_tables" => {
                    layer.lookup_tables = parse_json_str_list("artifacts.lookup_tables", entry)?;
                }
                "compiler_json" => layer.compiler_json = parse_json_compiler_list(entry)?,
                "on_stale" => {
                    layer.on_stale = Some(parse_json_audit("artifacts.on_stale", entry)?);
                }
                "on_missing" => {
                    layer.on_missing = Some(parse_json_audit("artifacts.on_missing", entry)?);
                }
                "max_artifact_bytes" => {
                    let cap = entry.as_u64().ok_or_else(|| {
                        KibanError::invalid_option(
                            "artifacts",
                            "max_artifact_bytes",
                            "expected non-negative integer",
                        )
                    })?;
                    layer.max_artifact_bytes = Some(cap);
                }
                "trust_unverified_hashes" => {
                    let trust = entry.as_bool().ok_or_else(|| {
                        KibanError::invalid_option(
                            "artifacts",
                            "trust_unverified_hashes",
                            "expected boolean",
                        )
                    })?;
                    layer.trust_unverified_hashes = Some(trust);
                }
                other => return Err(KibanError::unknown_option("artifacts", other)),
            }
        }
        Ok(layer)
    }
}

fn parse_json_str_list(key: &str, val: &Value) -> Result<Vec<String>, KibanError> {
    match val {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let text = item.as_str().ok_or_else(|| {
                    KibanError::invalid_option("artifacts", key, "expected strings")
                })?;
                out.push(text.to_owned());
            }
            Ok(out)
        }
        Value::Object(map) if map.is_empty() => Ok(Vec::new()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Err(
            KibanError::invalid_option("artifacts", key, "expected string or list of strings"),
        ),
    }
}

fn parse_json_audit(key: &str, val: &Value) -> Result<AuditLevel, KibanError> {
    let raw = val
        .as_str()
        .ok_or_else(|| KibanError::invalid_option("artifacts", key, "expected string"))?;
    AuditLevel::parse(raw)
}

fn parse_json_compiler_list(val: &Value) -> Result<Vec<CompilerJsonSpec>, KibanError> {
    if val.as_object().is_some_and(Map::is_empty) {
        return Ok(Vec::new());
    }
    let arr = val.as_array().ok_or_else(|| {
        KibanError::invalid_option("artifacts", "compiler_json", "expected array of tables")
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(parse_json_compiler_spec(item)?);
    }
    Ok(out)
}

fn parse_json_compiler_spec(val: &Value) -> Result<CompilerJsonSpec, KibanError> {
    let map = val.as_object().ok_or_else(|| {
        KibanError::invalid_option("artifacts", "compiler_json", "expected table")
    })?;
    let mut path = String::new();
    let mut format = None;
    let mut mapping = None;
    let mut severity_map = BTreeMap::new();
    for (key, entry) in map {
        match key.as_str() {
            "path" => {
                path = json_req_str("artifacts.compiler_json", "path", entry)?;
            }
            "format" => {
                let raw = json_req_str("artifacts.compiler_json", "format", entry)?;
                format = Some(CompilerJsonFormat::parse(&raw)?);
            }
            "mapping" => {
                let obj = entry.as_object().ok_or_else(|| {
                    KibanError::invalid_option(
                        "artifacts.compiler_json",
                        "mapping",
                        "expected table",
                    )
                })?;
                mapping = Some(parse_json_mapping(obj)?);
            }
            "severity_map" => {
                let obj = entry.as_object().ok_or_else(|| {
                    KibanError::invalid_option(
                        "artifacts.compiler_json",
                        "severity_map",
                        "expected table",
                    )
                })?;
                for (k, v) in obj {
                    let raw = json_req_str("artifacts.compiler_json.severity_map", k, v)?;
                    severity_map.insert(k.clone(), Severity::parse(&raw)?);
                }
            }
            other => return Err(KibanError::unknown_option("artifacts.compiler_json", other)),
        }
    }
    let format = format.ok_or_else(|| {
        KibanError::invalid_option("artifacts.compiler_json", "format", "missing format")
    })?;
    Ok(CompilerJsonSpec {
        path,
        format,
        mapping,
        severity_map,
    })
}

fn parse_json_mapping(obj: &Map<String, Value>) -> Result<CompilerJsonMapping, KibanError> {
    let mut m = CompilerJsonMapping::default();
    for (key, entry) in obj {
        let text = json_req_str("artifacts.compiler_json.mapping", key, entry)?;
        match key.as_str() {
            "path" => m.path = text,
            "line" => m.line = Some(text),
            "col" => m.col = Some(text),
            "code" => m.code = Some(text),
            "severity" => m.severity = Some(text),
            "message" => m.message = text,
            other => {
                return Err(KibanError::unknown_option(
                    "artifacts.compiler_json.mapping",
                    other,
                ));
            }
        }
    }
    Ok(m)
}

fn json_req_str(section: &str, key: &str, val: &Value) -> Result<String, KibanError> {
    val.as_str()
        .map(str::to_owned)
        .ok_or_else(|| KibanError::invalid_option(section, key, "expected string"))
}
