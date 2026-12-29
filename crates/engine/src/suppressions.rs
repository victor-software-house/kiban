//! Count-ratchet suppressions stored in `.kiban/suppressions.toml` keyed by
//! `(file, rule, count)`.

pub mod task_queue;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::Path,
};

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::{Severity, SuppressionsConfig},
    private_io::write_atomic,
};
use toml::Value as TomlValue;

/// Rule ID emitted when a saved suppression count sits above the live finding
/// count in strict mode.
pub const STALE_SUPPRESSION_RULE: &str = "kiban/stale-suppression";

/// Execution mode for the count-ratchet suppression pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RatchetMode {
    /// Enforce saved counts without editing `.kiban/suppressions.toml`.
    #[default]
    Check,
    /// Save all current `(file, rule)` finding counts into
    /// `.kiban/suppressions.toml`.
    SuppressAll,
    /// Lower saved counts to match current findings and drop zero entries.
    Prune,
}

/// Persisted `.kiban/suppressions.toml` structure.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SuppressionRatchetFile {
    /// Schema version (`1`).
    pub version: u32,
    /// Nested map of `rel_path -> rule_id -> allowed_count`.
    pub counts: BTreeMap<String, BTreeMap<String, usize>>,
}

impl SuppressionRatchetFile {
    /// Loads a count ratchet file if present, returning an empty file when
    /// missing.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on I/O failure or malformed TOML.
    pub fn load(path: &Path) -> Result<Self, KibanError> {
        if !path.is_file() {
            return Ok(Self {
                version: 1,
                counts: BTreeMap::new(),
            });
        }
        let raw = fs::read_to_string(path).map_err(|err| KibanError::io(path, err))?;
        let doc: TomlValue = toml::from_str(&raw).map_err(|err| {
            KibanError::parse(format!("suppressions file {}", path.display()), err)
        })?;
        let root = doc.as_table().ok_or_else(|| {
            KibanError::invalid_setting(
                format!("suppressions file {}", path.display()),
                doc.type_str(),
                "TOML table",
            )
        })?;
        let mut version = 1u32;
        let mut counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        for (key, val) in root {
            match key.as_str() {
                "version" => {
                    let parsed = val
                        .as_integer()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            KibanError::invalid_option(
                                path.display().to_string(),
                                "version",
                                "expected non-negative u32 integer",
                            )
                        })?;
                    version = parsed;
                }
                "counts" => {
                    let files_tbl = val.as_table().ok_or_else(|| {
                        KibanError::invalid_option(
                            path.display().to_string(),
                            "counts",
                            "expected TOML table",
                        )
                    })?;
                    for (file, rules_val) in files_tbl {
                        let rules_tbl = rules_val.as_table().ok_or_else(|| {
                            KibanError::invalid_option(
                                path.display().to_string(),
                                format!("counts.{file}"),
                                "expected TOML table",
                            )
                        })?;
                        let mut rule_map = BTreeMap::new();
                        for (rule_id, cap_val) in rules_tbl {
                            let cap = cap_val
                                .as_integer()
                                .and_then(|n| usize::try_from(n).ok())
                                .ok_or_else(|| {
                                    KibanError::invalid_option(
                                        path.display().to_string(),
                                        format!("counts.{file}.{rule_id}"),
                                        "expected non-negative integer",
                                    )
                                })?;
                            rule_map.insert(rule_id.clone(), cap);
                        }
                        counts.insert(file.clone(), rule_map);
                    }
                }
                other => {
                    return Err(KibanError::unknown_option(
                        format!("suppressions file {}", path.display()),
                        other,
                    ));
                }
            }
        }
        Ok(Self { version, counts })
    }

    /// Writes this ratchet file atomically (or removes it if empty).
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] on atomic write failure.
    pub fn save(&self, path: &Path) -> Result<(), KibanError> {
        if self.counts.is_empty() {
            if path.is_file() {
                fs::remove_file(path).map_err(|err| KibanError::io(path, err))?;
            }
            return Ok(());
        }
        let mut encoded = format!("version = {}\n", self.version);
        for (file, rules) in &self.counts {
            encoded.push('\n');
            let _ = writeln!(encoded, "[counts.{}]", quote_toml_basic_string(file));
            for (rule_id, cap) in rules {
                let _ = writeln!(encoded, "{} = {cap}", quote_toml_basic_string(rule_id));
            }
        }
        write_atomic(path, encoded.as_bytes())
    }
}

fn quote_toml_basic_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\u{08}' => out.push_str(r"\b"),
            '\t' => out.push_str(r"\t"),
            '\n' => out.push_str(r"\n"),
            '\u{0C}' => out.push_str(r"\f"),
            '\r' => out.push_str(r"\r"),
            c if c.is_control() => {
                let code = u32::from(c);
                if code <= 0xffff {
                    let _ = write!(out, "\\u{code:04X}");
                } else {
                    let _ = write!(out, "\\U{code:08X}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RatchetStrictness {
    Strict,
    Lenient,
}

fn count_live(diagnostics: &[Diagnostic]) -> BTreeMap<String, BTreeMap<String, usize>> {
    let mut live_counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for diag in diagnostics {
        if diag.severity == Severity::Off {
            continue;
        }
        *live_counts
            .entry(diag.path.clone())
            .or_default()
            .entry(diag.rule_id.clone())
            .or_insert(0) += 1;
    }
    live_counts
}

fn prune_saved_counts(
    saved: &SuppressionRatchetFile,
    live_counts: &BTreeMap<String, BTreeMap<String, usize>>,
    scoped_paths: Option<&BTreeSet<String>>,
) -> SuppressionRatchetFile {
    let mut pruned = BTreeMap::new();
    for (file, rules) in &saved.counts {
        if let Some(scope) = scoped_paths
            && !scope.contains(file)
        {
            pruned.insert(file.clone(), rules.clone());
            continue;
        }
        let mut kept_rules = BTreeMap::new();
        for (rule_id, &cap) in rules {
            let live = live_counts
                .get(file)
                .and_then(|m| m.get(rule_id))
                .copied()
                .unwrap_or(0);
            let next_cap = cap.min(live);
            if next_cap > 0 {
                kept_rules.insert(rule_id.clone(), next_cap);
            }
        }
        if !kept_rules.is_empty() {
            pruned.insert(file.clone(), kept_rules);
        }
    }
    SuppressionRatchetFile {
        version: 1,
        counts: pruned,
    }
}

/// Applies the count ratchet in `mode` against `diagnostics` and returns the
/// remaining diagnostics to report.
///
/// When `scoped_paths` is `Some`, only files inside `scoped_paths` are checked
/// for stale counts or updated during `--suppress-all` /
/// `--prune-suppressions`.
///
/// # Errors
///
/// Returns [`KibanError`] if reading or writing the suppressions file fails.
pub fn apply_count_ratchet(
    repo_root: &Path,
    config: &SuppressionsConfig,
    mode: RatchetMode,
    diagnostics: Vec<Diagnostic>,
    scoped_paths: Option<&BTreeSet<String>>,
) -> Result<Vec<Diagnostic>, KibanError> {
    let ratchet_path = repo_root.join(&config.path);
    let live_counts = count_live(&diagnostics);
    let strictness = if config.strict {
        RatchetStrictness::Strict
    } else {
        RatchetStrictness::Lenient
    };

    match mode {
        RatchetMode::SuppressAll => {
            let mut next_counts = if scoped_paths.is_some() {
                SuppressionRatchetFile::load(&ratchet_path)?.counts
            } else {
                BTreeMap::new()
            };
            if let Some(scope) = scoped_paths {
                for path in scope {
                    next_counts.remove(path);
                }
            }
            for (file, rules) in live_counts {
                if let Some(scope) = scoped_paths
                    && !scope.contains(&file)
                {
                    let entry = next_counts.entry(file).or_default();
                    for (rule_id, count) in rules {
                        let cap = entry.entry(rule_id).or_insert(0);
                        *cap = (*cap).max(count);
                    }
                } else {
                    next_counts.insert(file, rules);
                }
            }
            let next = SuppressionRatchetFile {
                version: 1,
                counts: next_counts,
            };
            next.save(&ratchet_path)?;
            Ok(Vec::new())
        }
        RatchetMode::Prune => {
            let saved = SuppressionRatchetFile::load(&ratchet_path)?;
            let next = prune_saved_counts(&saved, &live_counts, scoped_paths);
            next.save(&ratchet_path)?;
            Ok(apply_check_ratchet(
                &next,
                strictness,
                &live_counts,
                diagnostics,
                scoped_paths,
            ))
        }
        RatchetMode::Check => {
            if !ratchet_path.is_file() {
                return Ok(diagnostics);
            }
            let saved = SuppressionRatchetFile::load(&ratchet_path)?;
            Ok(apply_check_ratchet(
                &saved,
                strictness,
                &live_counts,
                diagnostics,
                scoped_paths,
            ))
        }
    }
}

fn apply_check_ratchet(
    saved: &SuppressionRatchetFile,
    strictness: RatchetStrictness,
    live_counts: &BTreeMap<String, BTreeMap<String, usize>>,
    diagnostics: Vec<Diagnostic>,
    scoped_paths: Option<&BTreeSet<String>>,
) -> Vec<Diagnostic> {
    let mut remaining_budget = saved.counts.clone();
    let mut out = Vec::new();

    for diag in diagnostics {
        let suppressed = remaining_budget
            .get_mut(&diag.path)
            .and_then(|rules| rules.get_mut(&diag.rule_id))
            .is_some_and(|cap| {
                if *cap > 0 {
                    *cap -= 1;
                    true
                } else {
                    false
                }
            });
        if !suppressed {
            out.push(diag);
        }
    }

    if strictness == RatchetStrictness::Strict {
        for (file, rules) in &saved.counts {
            if let Some(scope) = scoped_paths
                && !scope.contains(file)
            {
                continue;
            }
            for (rule_id, &cap) in rules {
                let live = live_counts
                    .get(file)
                    .and_then(|m| m.get(rule_id))
                    .copied()
                    .unwrap_or(0);
                if live < cap {
                    out.push(Diagnostic {
                        rule_id: STALE_SUPPRESSION_RULE.to_owned(),
                        path: file.clone(),
                        span: Span {
                            line: 1,
                            column: 1,
                            end_line: 1,
                            end_column: 1,
                            byte_start: 0,
                            byte_end: 0,
                        },
                        severity: Severity::Error,
                        message: format!(
                            "stale suppression cap for {rule_id:?}: saved {cap}, found {live}"
                        ),
                        note: Some(
                            "Run `kiban check --prune-suppressions` to shrink saved caps."
                                .to_owned(),
                        ),
                        fix: None,
                        related: Vec::new(),
                        rich_message: None,
                        rich_note: None,
                    });
                }
            }
        }
    }

    out
}
