//! Baseline file loading and JSON Schema rendering for `.kiban/baseline.toml`.

use std::{collections::BTreeMap, fs, path::Path};

use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::structure::{BASELINE_REL_PATH, structure_diag};

/// Parsed `.kiban/baseline.toml` file storing temporary caps.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BaselineFile {
    /// Line caps per file, keyed by relative POSIX path.
    #[serde(default)]
    pub files: BTreeMap<String, usize>,
    /// File caps per folder, keyed by relative POSIX path.
    #[serde(default)]
    pub directories: BTreeMap<String, usize>,
    /// Line caps per test file, keyed by relative POSIX path.
    #[serde(default)]
    pub test_files: BTreeMap<String, usize>,
    /// Copy caps per clone group, keyed by `<lang>:<hash>`.
    #[serde(default)]
    pub duplicates: BTreeMap<String, usize>,
    /// Diagnostic count caps keyed by `<path>::<rule_id>`.
    #[serde(default)]
    pub diagnostics: BTreeMap<String, usize>,
}

impl BaselineFile {
    /// Renders the JSON Schema for `.kiban/baseline.toml`.
    #[must_use]
    pub fn render_json_schema() -> String {
        let Self {
            files: _,
            directories: _,
            test_files: _,
            duplicates: _,
            diagnostics: _,
        } = Self::default();

        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "https://github.com/victor-software-house/kiban/schemas/baseline.schema.json",
            "title": "kiban baseline",
            "description": "Strict shrinking caps for temporary baseline entries in .kiban/baseline.toml.",
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "files": {
                    "type": "object",
                    "description": "Per-file non-test line count caps keyed by repository-relative POSIX path.",
                    "additionalProperties": {
                        "type": "integer",
                        "minimum": 1
                    }
                },
                "directories": {
                    "type": "object",
                    "description": "Per-directory Rust source file count caps keyed by repository-relative POSIX path.",
                    "additionalProperties": {
                        "type": "integer",
                        "minimum": 1
                    }
                },
                "test_files": {
                    "type": "object",
                    "description": "Per-file test line count caps keyed by repository-relative POSIX path.",
                    "additionalProperties": {
                        "type": "integer",
                        "minimum": 1
                    }
                },
                "duplicates": {
                    "type": "object",
                    "description": "Per-clone occurrence caps keyed by <lang>:<hash>.",
                    "additionalProperties": {
                        "type": "integer",
                        "minimum": 2
                    }
                },
                "diagnostics": {
                    "type": "object",
                    "description": "Per-file diagnostic count caps keyed by <path>::<rule_id>.",
                    "additionalProperties": {
                        "type": "integer",
                        "minimum": 1
                    }
                }
            }
        });
        let mut out = serde_json::to_string_pretty(&schema).unwrap_or_default();
        out.push('\n');
        out
    }
}

pub(crate) fn load_baseline(repo_root: &Path, out: &mut Vec<Diagnostic>) -> BaselineFile {
    let baseline_path = repo_root.join(BASELINE_REL_PATH);
    if !baseline_path.is_file() {
        return BaselineFile::default();
    }
    let result = fs::read_to_string(&baseline_path).map_or_else(
        |_| Err("cannot read .kiban/baseline.toml".to_owned()),
        |raw| {
            parse_baseline_toml(&raw).map_err(|err| format!("invalid .kiban/baseline.toml: {err}"))
        },
    );
    match result {
        Ok(parsed) => {
            if parsed.files.is_empty()
                && parsed.directories.is_empty()
                && parsed.test_files.is_empty()
                && parsed.duplicates.is_empty()
                && parsed.diagnostics.is_empty()
            {
                out.push(structure_diag(
                    BASELINE_REL_PATH,
                    Severity::Error,
                    "empty baseline file; remove .kiban/baseline.toml".to_owned(),
                    Some("Delete .kiban/baseline.toml when no temporary caps remain.".to_owned()),
                ));
            }
            parsed
        }
        Err(msg) => {
            out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                msg,
                None,
            ));
            BaselineFile::default()
        }
    }
}

fn parse_baseline_toml(raw: &str) -> Result<BaselineFile, String> {
    let doc: toml::Value = toml::from_str(raw).map_err(|err| err.to_string())?;
    let Some(root) = doc.as_table() else {
        return Err("expected a TOML table".to_owned());
    };
    let mut parsed = BaselineFile::default();
    for (key, value) in root {
        let target = match key.as_str() {
            "files" => &mut parsed.files,
            "directories" => &mut parsed.directories,
            "test_files" => &mut parsed.test_files,
            "duplicates" => &mut parsed.duplicates,
            "diagnostics" => &mut parsed.diagnostics,
            other => return Err(format!("unknown field `{other}`")),
        };
        let Some(entries) = value.as_table() else {
            return Err(format!("section `{key}` must be a table"));
        };
        for (entry_key, entry_val) in entries {
            let Some(num) = entry_val
                .as_integer()
                .and_then(|val| usize::try_from(val).ok())
            else {
                return Err(format!(
                    "entry `{key}.{entry_key}` must be a non-negative integer"
                ));
            };
            target.insert(entry_key.clone(), num);
        }
    }
    Ok(parsed)
}

/// Loads `.kiban/baseline.toml` when present and valid, or returns defaults.
#[must_use]
pub fn load_baseline_optional(repo_root: &Path) -> BaselineFile {
    let baseline_path = repo_root.join(BASELINE_REL_PATH);
    fs::read_to_string(&baseline_path)
        .ok()
        .and_then(|raw| parse_baseline_toml(&raw).ok())
        .unwrap_or_default()
}

/// Loads the `[diagnostics]` cap map from `.kiban/baseline.toml` if present.
pub(crate) fn load_diagnostic_baselines(repo_root: &Path) -> BTreeMap<String, usize> {
    load_baseline_optional(repo_root).diagnostics
}
