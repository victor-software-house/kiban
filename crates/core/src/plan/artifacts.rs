//! Settings for reading `index.scip`, lookup tables, and compiler JSON logs.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::{
    error::KibanError,
    plan::{AuditLevel, Severity},
};

/// Default maximum byte size read from any single artifact file (`128 MiB`).
pub const DEFAULT_MAX_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;

/// Supported compiler JSON diagnostic input formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CompilerJsonFormat {
    /// Rust `cargo check --message-format=json` line-delimited JSON.
    Cargo,
    /// TypeScript compiler JSON diagnostics.
    Tsc,
    /// Go `go build -json` or `go vet -json` diagnostics.
    Go,
    /// User-defined JSON records mapped with RFC 6901 JSON pointers.
    Custom,
}

impl CompilerJsonFormat {
    /// Accepted Luau string literals for `CompilerJsonFormat`.
    pub const LUAU_LITERALS: &[&str] = &["cargo", "tsc", "go", "custom"];

    /// Parses a compiler JSON format string (`cargo`, `tsc`, `go`, or
    /// `custom`).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] when `raw` is not a recognized
    /// format.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "cargo" => Ok(Self::Cargo),
            "tsc" => Ok(Self::Tsc),
            "go" => Ok(Self::Go),
            "custom" => Ok(Self::Custom),
            other => Err(KibanError::invalid_setting(
                "compiler_json.format",
                other,
                r#""cargo", "tsc", "go", or "custom""#,
            )),
        }
    }

    /// Returns the lowercase canonical label for this format.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Tsc => "tsc",
            Self::Go => "go",
            Self::Custom => "custom",
        }
    }
}

/// JSON pointer map for `custom` compiler JSON logs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CompilerJsonMapping {
    /// JSON pointer to the file path (required).
    pub path: String,
    /// Optional JSON pointer to the 1-based start line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Optional JSON pointer to the 1-based start column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<String>,
    /// Optional JSON pointer to the rule or error code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Optional JSON pointer to the raw level text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    /// JSON pointer to the message text (required).
    pub message: String,
}

impl CompilerJsonMapping {
    /// Checks that required pointers are set and valid RFC 6901 paths.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidOption`] when a pointer is empty or bad.
    pub fn validate(&self) -> Result<(), KibanError> {
        validate_required_pointer("path", &self.path)?;
        validate_required_pointer("message", &self.message)?;
        for (field, ptr) in [
            ("line", self.line.as_deref()),
            ("col", self.col.as_deref()),
            ("code", self.code.as_deref()),
            ("severity", self.severity.as_deref()),
        ] {
            if let Some(raw) = ptr {
                validate_json_pointer(field, raw)?;
            }
        }
        Ok(())
    }
}

/// One compiler JSON diagnostic input source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompilerJsonSpec {
    /// Path or glob to the compiler JSON file.
    pub path: String,
    /// Preset format (`cargo`, `tsc`, `go`) or `custom`.
    pub format: CompilerJsonFormat,
    /// Explicit JSON pointer mapping (required when `format == Custom`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<CompilerJsonMapping>,
    /// Optional raw severity label to `kiban` severity overrides.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub severity_map: BTreeMap<String, Severity>,
}

impl CompilerJsonSpec {
    /// Parses a CLI `--compiler-json <format>:<path>` specification.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidSetting`] when the separator is missing,
    /// the format is unknown, the path is empty, or `custom` is given without a
    /// Luau mapping.
    pub fn parse_cli_arg(raw: &str) -> Result<Self, KibanError> {
        let (fmt_raw, path_raw) = raw.split_once(':').ok_or_else(|| {
            KibanError::invalid_setting(
                "--compiler-json",
                raw,
                "<format>:<path> where format is cargo, tsc, or go",
            )
        })?;
        let format = CompilerJsonFormat::parse(fmt_raw.trim())?;
        let path = path_raw.trim();
        match (format, path.is_empty()) {
            (_, true) => Err(KibanError::invalid_setting(
                "--compiler-json",
                raw,
                "non-empty path after `<format>:`",
            )),
            (CompilerJsonFormat::Custom, false) => Err(KibanError::invalid_setting(
                "--compiler-json",
                raw,
                "custom format requires a `mapping` table in `.kiban/init.luau`",
            )),
            (
                CompilerJsonFormat::Cargo | CompilerJsonFormat::Tsc | CompilerJsonFormat::Go,
                false,
            ) => Ok(Self {
                path: path.to_owned(),
                format,
                mapping: None,
                severity_map: BTreeMap::new(),
            }),
        }
    }

    /// Validates that `path` is non-empty and any required `mapping` is valid.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidOption`] when required fields are missing
    /// or malformed.
    pub fn validate(&self) -> Result<(), KibanError> {
        if self.path.trim().is_empty() {
            return Err(KibanError::invalid_option(
                "artifacts.compiler_json",
                "path",
                "must be a non-empty file path or glob",
            ));
        }
        match (self.format, &self.mapping) {
            (CompilerJsonFormat::Custom, None) => Err(KibanError::invalid_option(
                "artifacts.compiler_json",
                "mapping",
                r#"required when format = "custom""#,
            )),
            (_, Some(mapping)) => mapping.validate(),
            (_, None) => Ok(()),
        }
    }
}

/// CLI overrides merged onto [`ArtifactsConfig`] for one run.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ArtifactsCliOverrides {
    /// Extra `index.scip` paths or globs from `--scip`.
    pub scip: Vec<String>,
    /// Extra lookup table paths or globs from `--lookup-table`.
    pub lookup_tables: Vec<String>,
    /// Extra compiler JSON logs from `--compiler-json`.
    pub compiler_json: Vec<CompilerJsonSpec>,
    /// Stale-file rule from `--on-stale-artifact`.
    pub on_stale: Option<AuditLevel>,
    /// Missing-file rule from `--on-missing-artifact`.
    pub on_missing: Option<AuditLevel>,
}

/// Offline artifact rules set via `artifacts { ... }` or
/// `configure "artifacts" { ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactsConfig {
    /// Paths or globs to `index.scip` files.
    #[serde(default)]
    pub scip: Vec<String>,
    /// Paths or globs to symbol lookup tables.
    #[serde(default)]
    pub lookup_tables: Vec<String>,
    /// Compiler JSON logs (`cargo`, `tsc`, `go`, or `custom`).
    #[serde(default)]
    pub compiler_json: Vec<CompilerJsonSpec>,
    /// Rule when an artifact is stale against disk.
    #[serde(default)]
    pub on_stale: AuditLevel,
    /// Rule when a path or glob matches no file.
    #[serde(default)]
    pub on_missing: AuditLevel,
    /// Max byte size read from one artifact file (default `128 MiB`).
    pub max_artifact_bytes: u64,
    /// Let hashless index files lift dead-code scores (default `false`).
    #[serde(default)]
    pub trust_unverified_hashes: bool,
}

impl Default for ArtifactsConfig {
    fn default() -> Self {
        Self {
            scip: Vec::new(),
            lookup_tables: Vec::new(),
            compiler_json: Vec::new(),
            on_stale: AuditLevel::Warn,
            on_missing: AuditLevel::Warn,
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            trust_unverified_hashes: false,
        }
    }
}

impl ArtifactsConfig {
    /// Returns `true` when no offline artifact inputs are configured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.scip.is_empty() && self.lookup_tables.is_empty() && self.compiler_json.is_empty()
    }

    /// Returns `true` when `self` equals [`ArtifactsConfig::default`].
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates byte caps and all configured compiler JSON mappings.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when `max_artifact_bytes` is zero or any
    /// `compiler_json` entry is invalid.
    pub fn validate(&self) -> Result<(), KibanError> {
        if self.max_artifact_bytes == 0 {
            return Err(KibanError::out_of_range(
                "artifacts.max_artifact_bytes",
                0,
                "must be greater than 0",
            ));
        }
        for spec in &self.compiler_json {
            spec.validate()?;
        }
        Ok(())
    }

    /// Layers CLI overrides onto `self`, returning the effective configuration.
    ///
    /// Repeatable path flags append to configured paths; scalar policies
    /// (`on_stale`, `on_missing`) replace the configured value when supplied.
    #[must_use]
    pub fn with_cli_overrides(mut self, cli: ArtifactsCliOverrides) -> Self {
        self.scip.extend(cli.scip);
        self.lookup_tables.extend(cli.lookup_tables);
        self.compiler_json.extend(cli.compiler_json);
        if let Some(level) = cli.on_stale {
            self.on_stale = level;
        }
        if let Some(level) = cli.on_missing {
            self.on_missing = level;
        }
        self
    }

    /// Parses an [`ArtifactsConfig`] from a `configure "artifacts"` JSON table.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on unknown keys or invalid field values.
    pub fn from_json(val: &Value) -> Result<Self, KibanError> {
        Ok(ArtifactsLayer::from_json(val)?.into_config())
    }
}

/// Partial `artifacts { ... }` or `configure "artifacts" { ... }` layer that
/// preserves explicit field presence so later blocks can reset scalars back to
/// their default values while still appending list entries.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct ArtifactsLayer {
    /// Appended `index.scip` paths or globs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scip: Vec<String>,
    /// Appended lookup table paths or globs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lookup_tables: Vec<String>,
    /// Appended compiler JSON diagnostic log specs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compiler_json: Vec<CompilerJsonSpec>,
    /// Explicit stale-artifact policy override, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_stale: Option<AuditLevel>,
    /// Explicit missing-artifact policy override, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_missing: Option<AuditLevel>,
    /// Explicit maximum artifact size cap override, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_artifact_bytes: Option<u64>,
    /// Explicit hashless-document trust override, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_unverified_hashes: Option<bool>,
}

impl ArtifactsLayer {
    /// Returns `true` when no artifact lists or explicit scalar overrides are
    /// set in this layer.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.scip.is_empty()
            && self.lookup_tables.is_empty()
            && self.compiler_json.is_empty()
            && self.on_stale.is_none()
            && self.on_missing.is_none()
            && self.max_artifact_bytes.is_none()
            && self.trust_unverified_hashes.is_none()
    }

    /// Parses an [`ArtifactsLayer`] from a JSON table, recording only keys
    /// explicitly present in the input.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on unknown keys or invalid field values.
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

    /// Merges `other` onto `self`: lists append in declaration order while any
    /// explicitly present scalar field in `other` overwrites `self` (including
    /// explicit resets back to default values).
    pub fn merge_from(&mut self, other: &Self) {
        self.scip.extend(other.scip.iter().cloned());
        self.lookup_tables
            .extend(other.lookup_tables.iter().cloned());
        self.compiler_json
            .extend(other.compiler_json.iter().cloned());
        if let Some(level) = other.on_stale {
            self.on_stale = Some(level);
        }
        if let Some(level) = other.on_missing {
            self.on_missing = Some(level);
        }
        if let Some(cap) = other.max_artifact_bytes {
            self.max_artifact_bytes = Some(cap);
        }
        if let Some(trust) = other.trust_unverified_hashes {
            self.trust_unverified_hashes = Some(trust);
        }
    }

    /// Validates any explicitly configured byte cap and compiler JSON specs.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when `max_artifact_bytes` is `Some(0)` or any
    /// compiler JSON spec is invalid.
    pub fn validate(&self) -> Result<(), KibanError> {
        if self.max_artifact_bytes == Some(0) {
            return Err(KibanError::out_of_range(
                "artifacts.max_artifact_bytes",
                0,
                "must be at least 1 byte",
            ));
        }
        for spec in &self.compiler_json {
            spec.validate()?;
        }
        Ok(())
    }

    /// Applies this layer onto `cfg`, appending list entries and overwriting
    /// any explicitly set scalar field.
    pub fn apply_to(&self, cfg: &mut ArtifactsConfig) {
        cfg.scip.extend(self.scip.iter().cloned());
        cfg.lookup_tables.extend(self.lookup_tables.iter().cloned());
        cfg.compiler_json.extend(self.compiler_json.iter().cloned());
        if let Some(level) = self.on_stale {
            cfg.on_stale = level;
        }
        if let Some(level) = self.on_missing {
            cfg.on_missing = level;
        }
        if let Some(cap) = self.max_artifact_bytes {
            cfg.max_artifact_bytes = cap;
        }
        if let Some(trust) = self.trust_unverified_hashes {
            cfg.trust_unverified_hashes = trust;
        }
    }

    /// Resolves this layer over [`ArtifactsConfig`] defaults without running
    /// validation.
    #[must_use]
    pub fn into_config(self) -> ArtifactsConfig {
        let mut cfg = ArtifactsConfig::default();
        self.apply_to(&mut cfg);
        cfg
    }

    /// Resolves this layer over defaults and validates the resulting
    /// [`ArtifactsConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when byte caps or compiler JSON mappings are
    /// invalid.
    pub fn resolve(self) -> Result<ArtifactsConfig, KibanError> {
        let cfg = self.into_config();
        cfg.validate()?;
        Ok(cfg)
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

fn validate_required_pointer(field: &str, raw: &str) -> Result<(), KibanError> {
    if raw.is_empty() {
        return Err(KibanError::invalid_option(
            "artifacts.compiler_json.mapping",
            field,
            "required JSON pointer cannot be empty",
        ));
    }
    validate_json_pointer(field, raw)
}

fn validate_json_pointer(field: &str, raw: &str) -> Result<(), KibanError> {
    if !raw.starts_with('/') {
        return Err(KibanError::invalid_option(
            "artifacts.compiler_json.mapping",
            field,
            format!("invalid JSON pointer {raw:?}: must start with '/'"),
        ));
    }
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return Err(KibanError::invalid_option(
                "artifacts.compiler_json.mapping",
                field,
                format!("invalid JSON pointer escape in {raw:?}: expected ~0 or ~1"),
            ));
        }
    }
    Ok(())
}
