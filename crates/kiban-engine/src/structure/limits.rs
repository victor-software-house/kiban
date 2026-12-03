use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::Severity;
use serde::Deserialize;

use super::{BASELINE_REL_PATH, StructureConfig, structure_diag};

#[derive(Debug, Default, Deserialize)]
pub(super) struct BaselineFile {
    #[serde(default)]
    pub(super) files: BTreeMap<String, usize>,
    #[serde(default)]
    pub(super) directories: BTreeMap<String, usize>,
}

pub(super) fn load_baseline(repo_root: &Path, out: &mut Vec<Diagnostic>) -> BaselineFile {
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
    let parsed: BaselineFile = match toml::from_str(&raw) {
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
    if parsed.files.is_empty() && parsed.directories.is_empty() {
        out.push(structure_diag(
            BASELINE_REL_PATH,
            Severity::Error,
            "empty baseline file; remove .kiban/baseline.toml".to_owned(),
            Some("Delete .kiban/baseline.toml when no temporary caps remain.".to_owned()),
        ));
    }
    parsed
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
        for dir in baseline.keys() {
            out.push(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale directory entry {dir} (directory limits disabled); remove it"),
                None,
            ));
        }
        return;
    }

    for (dir, &actual) in dir_counts {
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
            continue;
        }

        if actual <= config.max_dir_files {
            continue;
        }
        match baseline.get(dir) {
            None => out.push(structure_diag(
                dir,
                Severity::Error,
                format!(
                    "{dir}: {actual} source files exceeds limit {}",
                    config.max_dir_files
                ),
                Some("Group related modules into subdirectories.".to_owned()),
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
