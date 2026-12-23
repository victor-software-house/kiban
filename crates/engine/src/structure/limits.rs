use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use kiban_core::cache::FileStructureSummary;
use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::Severity;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{BASELINE_REL_PATH, StructureConfig, structure_diag};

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
    /// Copy caps per clone group, keyed by `<lang>:<hash>`.
    #[serde(default)]
    pub duplicates: BTreeMap<String, usize>,
}

impl BaselineFile {
    /// Renders the JSON Schema for `.kiban/baseline.toml` from
    /// [`BaselineFile`].
    #[must_use]
    pub fn render_json_schema() -> String {
        let Self {
            files: _,
            directories: _,
            duplicates: _,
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
                "duplicates": {
                    "type": "object",
                    "description": "Per-clone occurrence caps keyed by <lang>:<hash>.",
                    "additionalProperties": {
                        "type": "integer",
                        "minimum": 2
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
    let Ok(raw) = fs::read_to_string(&baseline_path) else {
        out.push(structure_diag(
            BASELINE_REL_PATH,
            Severity::Error,
            "cannot read .kiban/baseline.toml".to_owned(),
            None,
        ));
        return BaselineFile::default();
    };
    let parsed = match parse_baseline_toml(&raw) {
        Ok(parsed) => parsed,
        Err(err) => {
            out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("invalid .kiban/baseline.toml: {err}"),
                None,
            ));
            return BaselineFile::default();
        }
    };
    if parsed.files.is_empty() && parsed.directories.is_empty() && parsed.duplicates.is_empty() {
        out.push(structure_diag(
            BASELINE_REL_PATH,
            Severity::Error,
            "empty baseline file; remove .kiban/baseline.toml".to_owned(),
            Some("Delete .kiban/baseline.toml when no temporary caps remain.".to_owned()),
        ));
    }
    parsed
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
            "duplicates" => &mut parsed.duplicates,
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

pub(super) fn evaluate_file_limits(
    measured: &BTreeMap<&str, usize>,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    for (&path, &actual) in measured {
        if let Some(allowed) = config.allow.get(path) {
            if let Some(limit) = allowed.max_lines
                && actual > limit
            {
                out.push(structure_diag(
                    path,
                    Severity::Error,
                    format!(
                        "{path}: {actual} lines exceeds allowed limit {limit} ({})",
                        allowed.reason
                    ),
                    None,
                ));
            }
            continue;
        }

        if actual > config.fail_lines {
            match baseline.get(path) {
                None => out.push(structure_diag(
                    path,
                    Severity::Error,
                    format!("{path}: {actual} lines exceeds limit {}", config.fail_lines),
                    Some("Split the file into smaller submodules.".to_owned()),
                )),
                Some(&cap) if actual > cap => out.push(structure_diag(
                    path,
                    Severity::Error,
                    format!("{path}: {actual} lines grew past baseline {cap}"),
                    Some("Shrink the file back within its baseline cap.".to_owned()),
                )),
                Some(&cap) if cap > actual => out.push(structure_diag(
                    BASELINE_REL_PATH,
                    Severity::Error,
                    format!(
                        "loose baseline cap for {path} (baseline {cap}, actual {actual}); tighten to {actual}"
                    ),
                    Some(
                        "Update the entry in .kiban/baseline.toml to match actual lines."
                            .to_owned(),
                    ),
                )),
                Some(_) => {}
            }
        } else if actual > config.warn_lines {
            out.push(structure_diag(
                path,
                Severity::Warn,
                format!(
                    "{path}: {actual} lines (warns over {}, fails over {})",
                    config.warn_lines, config.fail_lines
                ),
                None,
            ));
        }
    }

    for (path, &cap) in baseline {
        if config.allow.contains_key(path) {
            out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale entry {path} (already in permanent allow); remove it"),
                None,
            ));
            continue;
        }
        match measured.get(path.as_str()) {
            None => out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale entry {path} (file no longer measured); remove it"),
                None,
            )),
            Some(&actual) if actual <= config.fail_lines => out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!(
                    "stale entry {path} ({actual} <= {}, was {cap}); remove it",
                    config.fail_lines
                ),
                None,
            )),
            Some(_) => {}
        }
    }
}

pub(super) fn evaluate_dir_limits(
    dir_counts: &BTreeMap<String, usize>,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    if config.max_dir_files == 0 {
        evaluate_dir_limits_disabled(dir_counts, config, baseline, out);
        return;
    }

    for (dir, &actual) in dir_counts {
        evaluate_dir_entry(dir, actual, config, baseline, out);
    }

    check_stale_dir_baselines(dir_counts, config, baseline, out);
}

fn evaluate_dir_limits_disabled(
    dir_counts: &BTreeMap<String, usize>,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    if config.warn_dir_files > 0 {
        for (dir, &actual) in dir_counts {
            if config.allow.contains_key(dir) {
                continue;
            }
            if actual > config.warn_dir_files {
                out.push(structure_diag(
                    dir,
                    Severity::Warn,
                    format!(
                        "{dir}: {actual} source files (warns over {})",
                        config.warn_dir_files
                    ),
                    Some(
                        "Group cohesive modules into subdirectories rather than splitting mechanically."
                            .to_owned(),
                    ),
                ));
            }
        }
    }
    for dir in baseline.keys() {
        out.push(structure_diag(
            BASELINE_REL_PATH,
            Severity::Error,
            format!("stale directory entry {dir} (directory limits disabled); remove it"),
            None,
        ));
    }
}

fn evaluate_dir_entry(
    dir: &str,
    actual: usize,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    if let Some(allowed) = config.allow.get(dir) {
        if let Some(limit) = allowed.max_files
            && actual > limit
        {
            out.push(structure_diag(
                dir,
                Severity::Error,
                format!(
                    "{dir}: {actual} source files exceeds allowed limit {limit} ({})",
                    allowed.reason
                ),
                None,
            ));
        }
        return;
    }

    if actual <= config.max_dir_files {
        if config.warn_dir_files > 0 && actual > config.warn_dir_files {
            out.push(structure_diag(
                dir,
                Severity::Warn,
                format!(
                    "{dir}: {actual} source files (warns over {}, fails over {})",
                    config.warn_dir_files, config.max_dir_files
                ),
                Some(
                    "Group cohesive modules into subdirectories rather than splitting mechanically."
                        .to_owned(),
                ),
            ));
        }
        return;
    }

    match baseline.get(dir) {
        None => out.push(structure_diag(
            dir,
            Severity::Error,
            format!(
                "{dir}: {actual} source files exceeds limit {}",
                config.max_dir_files
            ),
            Some(
                "Group cohesive modules into subdirectories; flat directory counts signal missing boundaries."
                    .to_owned(),
            ),
        )),
        Some(&cap) if actual > cap => out.push(structure_diag(
            dir,
            Severity::Error,
            format!("{dir}: {actual} source files grew past baseline {cap}"),
            None,
        )),
        Some(&cap) if cap > actual => out.push(structure_diag(
            BASELINE_REL_PATH,
            Severity::Error,
            format!(
                "loose directory baseline cap for {dir} (baseline {cap}, actual {actual}); tighten to {actual}"
            ),
            None,
        )),
        Some(_) => {}
    }
}

fn check_stale_dir_baselines(
    dir_counts: &BTreeMap<String, usize>,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    for (dir, &cap) in baseline {
        if config.allow.contains_key(dir) {
            out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale directory entry {dir} (already in permanent allow); remove it"),
                None,
            ));
            continue;
        }
        match dir_counts.get(dir) {
            None => out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale directory entry {dir} (directory no longer measured); remove it"),
                None,
            )),
            Some(&actual) if actual <= config.max_dir_files => out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!(
                    "stale directory entry {dir} ({actual} <= {}, was {cap}); remove it",
                    config.max_dir_files
                ),
                None,
            )),
            Some(_) => {}
        }
    }
}

pub(super) fn classify_test_only_files<'a>(
    summaries: &'a BTreeMap<String, FileStructureSummary>,
    manifest_roots: &BTreeSet<String>,
) -> BTreeSet<&'a str> {
    let direct_moved: BTreeSet<&str> = summaries
        .values()
        .flat_map(|summary| summary.moved_test_targets.iter().map(String::as_str))
        .collect();
    let all_mod_targets: BTreeSet<&str> = summaries
        .values()
        .flat_map(|summary| {
            summary
                .prod_mod_targets
                .iter()
                .chain(&summary.moved_test_targets)
                .map(String::as_str)
        })
        .collect();

    let mut prod_reachable: BTreeSet<&str> = BTreeSet::new();
    let mut prod_queue: Vec<&str> = summaries
        .keys()
        .map(String::as_str)
        .filter(|path| is_crate_root_file(path, manifest_roots) || !all_mod_targets.contains(path))
        .collect();
    while let Some(path) = prod_queue.pop() {
        let Some(summary) = summaries.get(path) else {
            continue;
        };
        for target in &summary.prod_mod_targets {
            let target_str = target.as_str();
            if prod_reachable.insert(target_str) {
                prod_queue.push(target_str);
            }
        }
    }

    let mut test_only: BTreeSet<&str> = BTreeSet::new();
    let mut test_queue: Vec<&str> = direct_moved
        .into_iter()
        .filter(|path| !is_crate_root_file(path, manifest_roots) && !prod_reachable.contains(path))
        .collect();
    while let Some(path) = test_queue.pop() {
        if !test_only.insert(path) {
            continue;
        }
        let Some(summary) = summaries.get(path) else {
            continue;
        };
        for target in summary
            .prod_mod_targets
            .iter()
            .chain(&summary.moved_test_targets)
        {
            let target_str = target.as_str();
            if !is_crate_root_file(target_str, manifest_roots)
                && !prod_reachable.contains(target_str)
            {
                test_queue.push(target_str);
            }
        }
    }

    test_only
}

fn is_crate_root_file(rel_path: &str, manifest_roots: &BTreeSet<String>) -> bool {
    if manifest_roots.contains(rel_path) {
        return true;
    }
    let file_name = rel_path.rsplit_once('/').map_or(rel_path, |(_, name)| name);
    if matches!(file_name, "lib.rs" | "main.rs") {
        return true;
    }
    let after_bin = rel_path
        .strip_prefix("src/bin/")
        .or_else(|| rel_path.rsplit_once("/src/bin/").map(|(_, rest)| rest));
    after_bin.is_some_and(|rest| !rest.contains('/'))
}
