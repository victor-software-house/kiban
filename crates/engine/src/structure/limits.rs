mod baseline;

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::{cache::FileStructureSummary, diagnostic::Diagnostic, plan::Severity};

pub use self::baseline::{BaselineFile, load_baseline_optional};
pub(crate) use self::baseline::{load_baseline, load_diagnostic_baselines};
use super::{BASELINE_REL_PATH, StructureConfig, structure_diag};

/// Line-limit scope (source files vs test files).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineLimitScope {
    Source,
    Test,
}

impl LineLimitScope {
    const fn thresholds(self, config: &StructureConfig) -> (usize, usize) {
        match self {
            Self::Source => (config.warn_lines, config.fail_lines),
            Self::Test => (config.test_warn_lines, config.test_fail_lines),
        }
    }

    const fn unit(self) -> &'static str {
        match self {
            Self::Source => "lines",
            Self::Test => "test lines",
        }
    }

    const fn entry_label(self) -> &'static str {
        match self {
            Self::Source => "entry",
            Self::Test => "test file entry",
        }
    }

    const fn split_hint(self) -> &'static str {
        match self {
            Self::Source => "Split the file into smaller submodules.",
            Self::Test => "Split tests by domain into focused test modules.",
        }
    }

    const fn shrink_hint(self) -> &'static str {
        match self {
            Self::Source => "Shrink the file back within its baseline cap.",
            Self::Test => "Shrink the test file back within its baseline cap.",
        }
    }

    const fn tighten_hint(self) -> &'static str {
        match self {
            Self::Source => "Update the entry in .kiban/baseline.toml to match actual lines.",
            Self::Test => {
                "Update the [test_files] entry in .kiban/baseline.toml to match actual lines."
            }
        }
    }

    const fn loose_label(self) -> &'static str {
        match self {
            Self::Source => "loose baseline cap",
            Self::Test => "loose test file baseline cap",
        }
    }
}

pub(super) fn evaluate_line_limits(
    scope: LineLimitScope,
    measured: &BTreeMap<&str, usize>,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    let (warn_lines, fail_lines) = scope.thresholds(config);
    let unit = scope.unit();
    let entry_label = scope.entry_label();

    if fail_lines == 0 {
        if warn_lines > 0 {
            out.extend(
                measured
                    .iter()
                    .filter(|&(&path, &actual)| {
                        !config.allow.contains_key(path) && actual > warn_lines
                    })
                    .map(|(&path, &actual)| {
                        structure_diag(
                            path,
                            Severity::Warn,
                            format!("{actual} {unit} (warns over {warn_lines})"),
                            None,
                        )
                    }),
            );
        }
        out.extend(baseline.keys().map(|path| {
            structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale {entry_label} {path} (limits disabled); remove it"),
                None,
            )
        }));
        return;
    }

    for (&path, &actual) in measured {
        if let Some(allowed) = config.allow.get(path) {
            if let Some(limit) = allowed.max_lines
                && actual > limit
            {
                out.push(structure_diag(
                    path,
                    Severity::Error,
                    format!(
                        "{actual} {unit} exceeds allowed limit {limit} ({})",
                        allowed.reason
                    ),
                    None,
                ));
            }
            continue;
        }

        if actual > fail_lines {
            let diag = match baseline.get(path) {
                None => Some(structure_diag(
                    path,
                    Severity::Error,
                    format!("{actual} {unit} exceeds limit {fail_lines}"),
                    Some(scope.split_hint().to_owned()),
                )),
                Some(&cap) if actual > cap => Some(structure_diag(
                    path,
                    Severity::Error,
                    format!("{actual} {unit} grew past baseline {cap}"),
                    Some(scope.shrink_hint().to_owned()),
                )),
                Some(&cap) if cap > actual => Some(structure_diag(
                    BASELINE_REL_PATH,
                    Severity::Error,
                    format!(
                        "{} for {path} (baseline {cap}, actual {actual}); tighten to {actual}",
                        scope.loose_label()
                    ),
                    Some(scope.tighten_hint().to_owned()),
                )),
                Some(_) => None,
            };
            if let Some(diag) = diag {
                out.push(diag);
            }
        } else if warn_lines > 0 && actual > warn_lines {
            out.push(structure_diag(
                path,
                Severity::Warn,
                format!("{actual} {unit} (warns over {warn_lines}, fails over {fail_lines})"),
                None,
            ));
        }
    }

    check_stale_line_baselines(scope, measured, config, baseline, out);
}

fn check_stale_line_baselines(
    scope: LineLimitScope,
    measured: &BTreeMap<&str, usize>,
    config: &StructureConfig,
    baseline: &BTreeMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    let (_, fail_lines) = scope.thresholds(config);
    let entry_label = scope.entry_label();
    out.extend(baseline.iter().filter_map(|(path, &cap)| {
        if config.allow.contains_key(path) {
            return Some(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale {entry_label} {path} (already in permanent allow); remove it"),
                None,
            ));
        }
        match measured.get(path.as_str()) {
            None => Some(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!("stale {entry_label} {path} (file no longer measured); remove it"),
                None,
            )),
            Some(&actual) if actual <= fail_lines => Some(structure_diag(
                BASELINE_REL_PATH,
                Severity::Error,
                format!(
                    "stale {entry_label} {path} ({actual} <= {fail_lines}, was {cap}); remove it"
                ),
                None,
            )),
            Some(_) => None,
        }
    }));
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
                        "{actual} source files (warns over {})",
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
                    "{actual} source files exceeds allowed limit {limit} ({})",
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
                    "{actual} source files (warns over {}, fails over {})",
                    config.warn_dir_files, config.max_dir_files
                ),
                Some(
                    "Group cohesive modules into subdirectories rather than splitting mechanically."
                        .to_owned(),
                ),
            ));
        }
    } else {
        match baseline.get(dir) {
            None => out.push(structure_diag(
                dir,
                Severity::Error,
                format!(
                    "{actual} source files exceeds limit {}",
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
                format!("{actual} source files grew past baseline {cap}"),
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
    let file_name = rel_path.rsplit_once('/').map_or(rel_path, |(_, name)| name);
    let after_bin = rel_path
        .strip_prefix("src/bin/")
        .or_else(|| rel_path.rsplit_once("/src/bin/").map(|(_, rest)| rest));
    manifest_roots.contains(rel_path)
        || matches!(file_name, "lib.rs" | "main.rs")
        || after_bin.is_some_and(|rest| !rest.contains('/'))
}
