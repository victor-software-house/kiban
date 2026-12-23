//! Count-ratchet suppressions stored in `.kiban/suppressions.toml` keyed by
//! `(file, rule, count)`.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Severity, SuppressionsConfig};
use kiban_core::private_io::write_atomic;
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
    /// Returns [`KibanError::Eval`] on I/O failure or malformed TOML.
    pub fn load(path: &Path) -> Result<Self, KibanError> {
        if !path.is_file() {
            return Ok(Self {
                version: 1,
                counts: BTreeMap::new(),
            });
        }
        let raw = fs::read_to_string(path).map_err(|err| KibanError::io(path, err))?;
        let doc: TomlValue = toml::from_str(&raw).map_err(|err| {
            KibanError::Eval(format!(
                "invalid suppressions file {}: {err}",
                path.display()
            ))
        })?;
        let Some(root) = doc.as_table() else {
            return Err(KibanError::Eval(format!(
                "invalid suppressions file {}: expected TOML table",
                path.display()
            )));
        };
        let mut version = 1u32;
        let mut counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        for (key, val) in root {
            match key.as_str() {
                "version" => {
                    let parsed = val
                        .as_integer()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            KibanError::Eval(format!("invalid `version` in {}", path.display()))
                        })?;
                    version = parsed;
                }
                "counts" => {
                    let files_tbl = val.as_table().ok_or_else(|| {
                        KibanError::Eval(format!("invalid `counts` table in {}", path.display()))
                    })?;
                    for (file, rules_val) in files_tbl {
                        let rules_tbl = rules_val.as_table().ok_or_else(|| {
                            KibanError::Eval(format!(
                                "invalid counts entry for {file:?} in {}",
                                path.display()
                            ))
                        })?;
                        let mut rule_map = BTreeMap::new();
                        for (rule_id, cap_val) in rules_tbl {
                            let cap = cap_val
                                .as_integer()
                                .and_then(|n| usize::try_from(n).ok())
                                .ok_or_else(|| {
                                    KibanError::Eval(format!(
                                        "invalid count for {file:?} / {rule_id:?} in {}",
                                        path.display()
                                    ))
                                })?;
                            rule_map.insert(rule_id.clone(), cap);
                        }
                        counts.insert(file.clone(), rule_map);
                    }
                }
                other => {
                    return Err(KibanError::Eval(format!(
                        "unknown key {other:?} in suppressions file {}",
                        path.display()
                    )));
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
            let _ = writeln!(encoded, "[counts.{file:?}]");
            for (rule_id, cap) in rules {
                let _ = writeln!(encoded, "{rule_id:?} = {cap}");
            }
        }
        write_atomic(path, encoded.as_bytes())
    }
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
) -> SuppressionRatchetFile {
    let mut pruned = BTreeMap::new();
    for (file, rules) in &saved.counts {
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
/// # Errors
///
/// Returns [`KibanError`] if reading or writing the suppressions file fails.
pub fn apply_count_ratchet(
    repo_root: &Path,
    config: &SuppressionsConfig,
    mode: RatchetMode,
    diagnostics: Vec<Diagnostic>,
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
            let next = SuppressionRatchetFile {
                version: 1,
                counts: live_counts,
            };
            next.save(&ratchet_path)?;
            Ok(Vec::new())
        }
        RatchetMode::Prune => {
            let saved = SuppressionRatchetFile::load(&ratchet_path)?;
            let next = prune_saved_counts(&saved, &live_counts);
            next.save(&ratchet_path)?;
            Ok(apply_check_ratchet(
                &next,
                strictness,
                &live_counts,
                diagnostics,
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
            ))
        }
    }
}

fn apply_check_ratchet(
    saved: &SuppressionRatchetFile,
    strictness: RatchetStrictness,
    live_counts: &BTreeMap<String, BTreeMap<String, usize>>,
    diagnostics: Vec<Diagnostic>,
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
                    });
                }
            }
        }
    }

    out
}
