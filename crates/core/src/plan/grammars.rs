//! Config types for dynamic Tree-sitter grammars and language profiles.

#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    env::consts::{ARCH, OS},
    path::{Path, PathBuf},
};

use bok::{Partial, With};
use serde::Serialize;
use serde_json::{Map, Value};

use super::{AuditLevel, Plan};
use crate::error::KibanError;

/// Default prefix prepended to a language ID when `symbol` is omitted.
pub const DEFAULT_GRAMMAR_SYMBOL_PREFIX: &str = "tree_sitter_";

/// Platform target key for the current host (`darwin_arm64`, `linux_x64`,
/// `linux_arm64`, `windows_x64`, etc.).
#[must_use]
pub fn current_platform_key() -> &'static str {
    match (OS, ARCH) {
        ("macos", "aarch64") => "darwin_arm64",
        ("macos", "x86_64") => "darwin_x64",
        ("linux", "x86_64") => "linux_x64",
        ("linux", "aarch64") => "linux_arm64",
        ("windows", "x86_64") => "windows_x64",
        ("windows", "aarch64") => "windows_arm64",
        _ => "unknown",
    }
}

/// Shared library location for one dynamic Tree-sitter grammar.
///
/// Accepts either a single string (explicit path or filename resolved inside
/// `grammars.search_paths`) or a platform-keyed map (such as `darwin_arm64`,
/// `linux_x64`, `linux_arm64`, `windows_x64`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum GrammarLibrarySpec {
    /// Explicit file path or bare library filename looked up in `search_paths`.
    Path(String),
    /// Per-target map from platform key to file path or bare filename.
    Targets(BTreeMap<String, String>),
}

impl GrammarLibrarySpec {
    /// Resolves the configured library string for `platform_key`.
    #[must_use]
    pub fn resolve_for_platform(&self, platform_key: &str) -> Option<&str> {
        match self {
            Self::Path(raw) => Some(raw.as_str()),
            Self::Targets(map) => map.get(platform_key).map(String::as_str),
        }
    }

    /// Validates that the configured path or platform map is non-empty.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidOption`] when a path string is blank or a
    /// target map has no entries.
    pub fn validate(&self, lang_id: &str) -> Result<(), KibanError> {
        match self {
            Self::Path(raw) => {
                if raw.trim().is_empty() {
                    return Err(KibanError::invalid_option(
                        format!("grammars.dynamic.{lang_id}"),
                        "library",
                        "must be a non-empty file path or filename",
                    ));
                }
            }
            Self::Targets(map) => {
                if map.is_empty() {
                    return Err(KibanError::invalid_option(
                        format!("grammars.dynamic.{lang_id}"),
                        "library",
                        "platform map must contain at least one target entry",
                    ));
                }
                for (target, raw) in map {
                    if target.trim().is_empty() || raw.trim().is_empty() {
                        return Err(KibanError::invalid_option(
                            format!("grammars.dynamic.{lang_id}"),
                            "library",
                            "platform target keys and library paths must be non-empty",
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Configuration for one user-supplied dynamic Tree-sitter grammar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DynamicGrammarSpec {
    /// Explicit library path, platform target map, or filename found in
    /// `grammars.search_paths`.
    pub library: GrammarLibrarySpec,
    /// Exported C symbol name (defaults to `"tree_sitter_<lang_id>"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// File extensions matched without leading dots (for example `["sql"]`).
    pub extensions: Vec<String>,
    /// Exact file basenames matched (for example `["Justfile"]`).
    pub filenames: Vec<String>,
    /// Optional 64-character hex SHA-256 hash verified before opening the
    /// library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Tree-sitter node kinds that group statements for clones and indexing.
    pub statement_containers: Vec<String>,
    /// Single-line comment prefixes used for inline disable comments.
    pub comment_prefixes: Vec<String>,
    /// Tree-sitter delimiter node names given zero weight in clones
    /// (serialized as `delimiter_kinds`).
    #[serde(rename = "delimiter_kinds")]
    pub delimiters: Vec<String>,
    /// Tree-sitter comment or trivia node names skipped in clones and scanned
    /// for inline disable comments (serialized as `ignore_node_kinds`).
    #[serde(rename = "ignore_node_kinds")]
    pub ignored_nodes: Vec<String>,
    /// Tree-sitter subtree node names skipped entirely during clone extraction
    /// (for example imports or package headers; serialized as
    /// `skip_node_kinds`).
    #[serde(default, rename = "skip_node_kinds")]
    pub skipped_nodes: Vec<String>,
}

impl DynamicGrammarSpec {
    /// Returns the effective C symbol name for `lang_id`.
    #[must_use]
    pub fn effective_symbol(&self, lang_id: &str) -> String {
        self.symbol
            .as_deref()
            .filter(|sym| !sym.trim().is_empty())
            .map_or_else(
                || {
                    format!(
                        "{DEFAULT_GRAMMAR_SYMBOL_PREFIX}{}",
                        lang_id.replace('-', "_")
                    )
                },
                str::to_owned,
            )
    }

    /// Returns `true` when `path` matches one of this grammar's `filenames` or
    /// `extensions`.
    #[must_use]
    pub fn matches_path(&self, path: &Path) -> bool {
        let filename_hit = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| self.filenames.iter().any(|candidate| candidate == name));
        if filename_hit {
            return true;
        }
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                self.extensions
                    .iter()
                    .any(|candidate| candidate.trim_start_matches('.').eq_ignore_ascii_case(ext))
            })
    }

    /// Validates all fields of this grammar entry.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidOption`] or [`KibanError::InvalidSetting`]
    /// when `library`, `symbol`, `sha256`, or matcher lists contain invalid
    /// values.
    pub fn validate(&self, lang_id: &str) -> Result<(), KibanError> {
        let section = format!("grammars.dynamic.{lang_id}");
        self.library.validate(lang_id)?;
        if let Some(sym) = self.symbol.as_deref()
            && (sym.trim().is_empty() || sym.contains('\0'))
        {
            return Err(KibanError::invalid_option(
                &section,
                "symbol",
                "must be a non-empty C symbol name without NUL bytes",
            ));
        }
        if let Some(hash) = self.sha256.as_deref() {
            validate_sha256_hex(lang_id, hash)?;
        }
        validate_non_empty_entries(&section, "extensions", &self.extensions)?;
        validate_non_empty_entries(&section, "filenames", &self.filenames)?;
        validate_non_empty_entries(&section, "statement_containers", &self.statement_containers)?;
        validate_non_empty_entries(&section, "comment_prefixes", &self.comment_prefixes)?;
        validate_non_empty_entries(&section, "delimiter_kinds", &self.delimiters)?;
        validate_non_empty_entries(&section, "ignore_node_kinds", &self.ignored_nodes)?;
        validate_non_empty_entries(&section, "skip_node_kinds", &self.skipped_nodes)?;
        Ok(())
    }
}

/// CLI toggle for dynamic grammar loading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DynamicGrammarMode {
    /// Inherit `grammars.disable_dynamic` from `.kiban/init.luau`.
    #[default]
    Inherit,
    /// Disable all dynamic grammar loading (`--no-dynamic-grammars`).
    Disabled,
}

/// CLI overrides layered onto [`GrammarsConfig`] after config evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrammarsCliOverrides {
    /// Extra folders prepended to `grammars.search_paths` (`--grammar-dir`).
    pub grammar_dirs: Vec<PathBuf>,
    /// Toggle from `--no-dynamic-grammars`.
    pub mode: DynamicGrammarMode,
    /// Severity override from `--on-missing-grammar`.
    pub on_missing: Option<AuditLevel>,
}

/// Top-level `grammars { ... }` and `configure "grammars"` settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Partial, With)]
#[bok(partial(name = "GrammarsPatch", derive(Debug, Clone, PartialEq, Eq)))]
pub struct GrammarsConfig {
    /// Ordered local folders searched for bare library names.
    pub search_paths: Vec<String>,
    /// Dynamic grammar entries keyed by lowercase language ID.
    pub dynamic: BTreeMap<String, DynamicGrammarSpec>,
    /// Severity when a dynamic library file is missing (default `warn`).
    pub on_missing: AuditLevel,
    /// Severity when a dynamic grammar ABI is unsupported (default `warn`).
    pub on_abi_mismatch: AuditLevel,
    /// Turns off all dynamic grammar loading when `true` (default `false`).
    pub disable_dynamic: bool,
}

impl Default for GrammarsConfig {
    fn default() -> Self {
        Self {
            search_paths: Vec::new(),
            dynamic: BTreeMap::new(),
            on_missing: AuditLevel::Warn,
            on_abi_mismatch: AuditLevel::Warn,
            disable_dynamic: false,
        }
    }
}

impl GrammarsPatch {
    /// Parses and validates a partial `grammars` JSON table (from
    /// `grammars { ... }` or `configure "grammars" { ... }`).
    ///
    /// Fields omitted from `val` stay `None` so layering preserves prior
    /// explicit scalar settings without sentinel tracking.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when unknown fields, bad types, or invalid
    /// grammar settings are present.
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

impl GrammarsConfig {
    /// Returns `true` when this config equals [`Self::default`].
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Parses and validates a full `grammars` JSON table layered over
    /// [`Self::default`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when unknown fields, bad types, or invalid
    /// grammar settings are present.
    pub fn from_json_override(val: &Value) -> Result<Self, KibanError> {
        let patch = GrammarsPatch::from_json_override(val)?;
        let mut cfg = Self::default();
        cfg.apply_patch(patch);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Resolves effective [`GrammarsConfig`] from `plan` layered with `cli`
    /// overrides.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when `configure "grammars"` or merged entries
    /// fail validation.
    pub fn from_plan_with_cli(plan: &Plan, cli: &GrammarsCliOverrides) -> Result<Self, KibanError> {
        let mut cfg = plan.grammars.clone();
        if let Some(val) = plan.overrides.get("grammars") {
            cfg.apply_patch(GrammarsPatch::from_json_override(val)?);
        }
        cfg.apply_cli_overrides(cli);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Applies a validated [`GrammarsPatch`] onto `self`.
    ///
    /// Omitted scalar fields (`None`) keep their existing values on `self`.
    pub fn apply_patch(&mut self, patch: GrammarsPatch) {
        if let Some(paths) = patch.search_paths {
            for path in paths {
                if !self.search_paths.contains(&path) {
                    self.search_paths.push(path);
                }
            }
        }
        if let Some(dynamic) = patch.dynamic {
            self.dynamic.extend(dynamic);
        }
        if let Some(on_missing) = patch.on_missing {
            self.on_missing = on_missing;
        }
        if let Some(on_abi_mismatch) = patch.on_abi_mismatch {
            self.on_abi_mismatch = on_abi_mismatch;
        }
        if let Some(disable_dynamic) = patch.disable_dynamic {
            self.disable_dynamic = disable_dynamic;
        }
    }

    /// Applies CLI flag overrides on top of configured values.
    ///
    /// `--grammar-dir` entries prepend ahead of configured `search_paths` so
    /// explicit CLI paths take precedence.
    pub fn apply_cli_overrides(&mut self, cli: &GrammarsCliOverrides) {
        if !cli.grammar_dirs.is_empty() {
            let mut merged = Vec::with_capacity(cli.grammar_dirs.len() + self.search_paths.len());
            for dir in &cli.grammar_dirs {
                let raw = dir.to_string_lossy().into_owned();
                if !merged.contains(&raw) {
                    merged.push(raw);
                }
            }
            for existing in self.search_paths.drain(..) {
                if !merged.contains(&existing) {
                    merged.push(existing);
                }
            }
            self.search_paths = merged;
        }
        if cli.mode == DynamicGrammarMode::Disabled {
            self.disable_dynamic = true;
        }
        if let Some(level) = cli.on_missing {
            self.on_missing = level;
        }
    }

    /// Looks up a configured dynamic grammar matching `path` by filename or
    /// extension, returning `(lang_id, spec)`.
    #[must_use]
    pub fn find_by_path(&self, path: &Path) -> Option<(&str, &DynamicGrammarSpec)> {
        self.dynamic
            .iter()
            .find(|(_, spec)| spec.matches_path(path))
            .map(|(id, spec)| (id.as_str(), spec))
    }

    /// Validates search paths, language IDs, and every dynamic grammar spec.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when any search path, language ID, SHA-256 pin,
    /// or grammar entry is invalid.
    pub fn validate(&self) -> Result<(), KibanError> {
        validate_non_empty_entries("grammars", "search_paths", &self.search_paths)?;
        for (lang_id, spec) in &self.dynamic {
            validate_lang_id(lang_id)?;
            spec.validate(lang_id)?;
        }
        Ok(())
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

fn validate_lang_id(lang_id: &str) -> Result<(), KibanError> {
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

fn validate_sha256_hex(lang_id: &str, raw: &str) -> Result<(), KibanError> {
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

fn validate_non_empty_entries(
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
