//! Native `OpenSpec` word-budget checks (`specs/budget`).

#[cfg(test)]
mod tests;

use std::{collections::BTreeSet, env, fs, num::NonZeroUsize, path::Path};

use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    pack::OPENSPEC_PACKS,
    plan::{Plan, Severity},
};
use regex::Regex;
use serde::Deserialize;

use super::{Selector, line_span, pack_or_selector_active, parse_rule_config, rule_selected};
use crate::files::DiscoveredFile;

/// Canonical rule ID for `OpenSpec` word budgets.
pub const SPECS_BUDGET_RULE: &str = "specs/budget";

const BUDGET_NAMES: &[&str] = &["proposal", "design", "tasks", "note", "spec", "research"];

/// Word limits applied to open `OpenSpec` change documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpecsBudgets {
    /// Max words for `openspec/changes/<name>/proposal.md`.
    pub proposal: usize,
    /// Max words for `openspec/changes/<name>/design.md`.
    pub design: usize,
    /// Max words for task text in `openspec/changes/<name>/tasks.md`.
    pub tasks: usize,
    /// Max words for each dated evidence note in `tasks.md`.
    pub note: usize,
    /// Max words for `openspec/changes/<name>/specs/**/spec.md`.
    pub spec: usize,
    /// Max words for `openspec/changes/<name>/research.md`.
    pub research: usize,
}

impl Default for SpecsBudgets {
    fn default() -> Self {
        Self {
            proposal: 600,
            design: 2500,
            tasks: 1500,
            note: 60,
            spec: 1200,
            research: 2500,
        }
    }
}

impl SpecsBudgets {
    /// Parses a space-separated `OPENSPEC_BUDGETS` string such as
    /// `"proposal=600 design=2500 tasks=1500 note=60 spec=1200 research=2500"`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError`] when a pair is malformed, unknown,
    /// duplicated, non-positive, or missing any required budget name.
    pub fn parse_env_spec(raw: &str) -> Result<Self, KibanError> {
        let pairs: Vec<&str> = raw.split_whitespace().collect();
        if pairs.is_empty() {
            return Err(KibanError::Plan(
                "OPENSPEC_BUDGETS is not set; set name=words pairs, such as proposal=600"
                    .to_owned(),
            ));
        }

        let mut seen = BTreeSet::new();
        let mut budgets = Self::default();
        for pair in pairs {
            let (name, words) = parse_budget_pair(pair, &mut seen)?;
            match name {
                "proposal" => budgets.proposal = words,
                "design" => budgets.design = words,
                "tasks" => budgets.tasks = words,
                "note" => budgets.note = words,
                "spec" => budgets.spec = words,
                "research" => budgets.research = words,
                _ => {}
            }
        }

        for required in BUDGET_NAMES {
            if !seen.contains(required) {
                return Err(KibanError::invalid_option(
                    "OPENSPEC_BUDGETS",
                    *required,
                    "missing required budget",
                ));
            }
        }
        Ok(budgets)
    }

    fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let mut budgets = if let Ok(raw) = env::var("OPENSPEC_BUDGETS")
            && !raw.trim().is_empty()
        {
            Self::parse_env_spec(&raw)?
        } else {
            Self::default()
        };

        let opts: SpecsBudgetOptions = parse_rule_config(plan, SPECS_BUDGET_RULE)?;
        if let Some(n) = opts.proposal {
            budgets.proposal = n.get();
        }
        if let Some(n) = opts.design {
            budgets.design = n.get();
        }
        if let Some(n) = opts.tasks {
            budgets.tasks = n.get();
        }
        if let Some(n) = opts.note {
            budgets.note = n.get();
        }
        if let Some(n) = opts.spec {
            budgets.spec = n.get();
        }
        if let Some(n) = opts.research {
            budgets.research = n.get();
        }
        Ok(budgets)
    }

    fn limit_for_path(self, rel_path: &str) -> Option<(usize, bool)> {
        let rest = rel_path.strip_prefix("openspec/changes/")?;
        if rest.starts_with("archive/") {
            return None;
        }
        let (_change, tail) = rest.split_once('/')?;
        match tail {
            "proposal.md" => Some((self.proposal, false)),
            "design.md" => Some((self.design, false)),
            "tasks.md" => Some((self.tasks, true)),
            "research.md" => Some((self.research, false)),
            _ if tail.starts_with("specs/") && tail.ends_with("/spec.md") => {
                Some((self.spec, false))
            }
            _ => None,
        }
    }
}

/// Evaluates `specs/budget` across open changes under `openspec/changes/`.
///
/// # Errors
///
/// Fails with [`KibanError`] when `OPENSPEC_BUDGETS` is invalid or a Markdown
/// file cannot be read.
pub fn evaluate_specs_budget(
    _repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    if !pack_or_selector_active(plan, selectors, OPENSPEC_PACKS, "specs")
        || !rule_selected(plan, selectors, SPECS_BUDGET_RULE)
    {
        return Ok(Vec::new());
    }
    let budgets = SpecsBudgets::from_plan(plan)?;
    let patterns = BudgetPatterns::compile()?;
    let mut out = Vec::new();
    for file in discovered {
        if budgets.limit_for_path(&file.display_path).is_none() {
            continue;
        }
        let source =
            fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
        out.extend(check_one_budget_file(
            &file.display_path,
            &source,
            budgets,
            &patterns,
        ));
    }
    Ok(out)
}

/// Evaluates `specs/budget` against one in-memory Markdown buffer (used by
/// `kiban lsp`).
///
/// # Errors
///
/// Fails with [`KibanError`] when `OPENSPEC_BUDGETS` is invalid.
pub fn evaluate_specs_buffer(
    plan: &Plan,
    rel_path: &str,
    source: &str,
) -> Result<Vec<Diagnostic>, KibanError> {
    if !pack_or_selector_active(plan, &[], OPENSPEC_PACKS, "specs")
        || !rule_selected(plan, &[], SPECS_BUDGET_RULE)
    {
        return Ok(Vec::new());
    }
    let budgets = SpecsBudgets::from_plan(plan)?;
    budgets.limit_for_path(rel_path).map_or_else(
        || Ok(Vec::new()),
        |_| {
            let patterns = BudgetPatterns::compile()?;
            Ok(check_one_budget_file(rel_path, source, budgets, &patterns))
        },
    )
}

/// Evaluates one `OpenSpec` change file against explicit `budgets`.
///
/// # Errors
///
/// Fails with [`KibanError`] if internal patterns fail to compile.
pub fn check_budget_text(
    rel_path: &str,
    source: &str,
    budgets: SpecsBudgets,
) -> Result<Vec<Diagnostic>, KibanError> {
    let patterns = BudgetPatterns::compile()?;
    Ok(check_one_budget_file(rel_path, source, budgets, &patterns))
}

struct BudgetPatterns {
    evidence_note_start: Regex,
}

impl BudgetPatterns {
    fn compile() -> Result<Self, KibanError> {
        let map_err = |err: regex::Error| KibanError::operation("specs regex", err);
        Ok(Self {
            evidence_note_start: Regex::new(r"^[ \t]+[-*+][ \t]+\[?[0-9]{4}-[0-9]{2}-[0-9]{2}")
                .map_err(map_err)?,
        })
    }
}

fn parse_budget_pair<'a>(
    pair: &'a str,
    seen: &mut BTreeSet<&'a str>,
) -> Result<(&'a str, usize), KibanError> {
    let (name, words_raw) = pair.split_once('=').ok_or_else(|| {
        KibanError::invalid_setting(
            "OPENSPEC_BUDGETS",
            pair,
            "name=words pair with '=words' after the name",
        )
    })?;
    if !BUDGET_NAMES.contains(&name) {
        return Err(KibanError::unknown_reference(
            "OPENSPEC_BUDGETS budget",
            name,
        ));
    }
    seen.insert(name)
        .then_some(())
        .ok_or_else(|| KibanError::duplicate_id("OPENSPEC_BUDGETS budget", name))?;
    let valid_digits = !words_raw.is_empty()
        && !words_raw.starts_with('0')
        && words_raw.bytes().all(|b| b.is_ascii_digit());
    let words = valid_digits
        .then(|| {
            words_raw
                .parse::<usize>()
                .map_err(|err| KibanError::parse(format!("OPENSPEC_BUDGETS `{pair}`"), err))
        })
        .transpose()?
        .ok_or_else(|| {
            KibanError::invalid_setting(
                "OPENSPEC_BUDGETS",
                pair,
                "a positive whole number for words",
            )
        })?;
    Ok((name, words))
}

fn is_ref_link_definition(line: &str) -> bool {
    let Some(rest) = line
        .trim_matches([' ', '\t'])
        .strip_prefix('[')
        .and_then(|after_open| after_open.split_once("]:"))
        .filter(|(label, _)| !label.is_empty() && !label.starts_with('^') && !label.contains(']'))
        .map(|(_, after_colon)| after_colon.trim_start_matches([' ', '\t']))
        .filter(|rest| !rest.is_empty())
    else {
        return false;
    };
    rest.split_once([' ', '\t']).is_none_or(|(_, tail)| {
        let title = tail.trim_start_matches([' ', '\t']);
        title
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .is_some_and(|inner| !inner.contains('"'))
            || title
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .is_some_and(|inner| !inner.contains(')'))
    })
}

fn check_one_budget_file(
    rel_path: &str,
    source: &str,
    budgets: SpecsBudgets,
    patterns: &BudgetPatterns,
) -> Vec<Diagnostic> {
    let Some((limit, is_tasks)) = budgets.limit_for_path(rel_path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut words = 0usize;
    let mut active_note: Option<(usize, usize, usize)> = None;

    for (idx, raw) in source.lines().enumerate() {
        let line_num = idx + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if is_ref_link_definition(line) {
            continue;
        }
        let token_count = line.split_whitespace().count();
        if !is_tasks {
            words += token_count;
            continue;
        }
        let indent = line
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        if let Some((note_line, note_indent, note_words)) = active_note
            && token_count > 0
            && indent <= note_indent
        {
            flush_note(
                rel_path,
                source,
                note_line,
                note_words,
                budgets.note,
                &mut out,
            );
            active_note = None;
        }
        if active_note.is_none() && patterns.evidence_note_start.is_match(line) {
            active_note = Some((line_num, indent, 0));
        }
        if let Some((_, _, ref mut note_words)) = active_note {
            *note_words += token_count;
        } else {
            words += token_count;
        }
    }

    if let Some((note_line, _, note_words)) = active_note {
        flush_note(
            rel_path,
            source,
            note_line,
            note_words,
            budgets.note,
            &mut out,
        );
    }

    if words > limit {
        out.push(Diagnostic {
            rule_id: SPECS_BUDGET_RULE.to_owned(),
            path: rel_path.to_owned(),
            span: line_span(source, 1),
            severity: Severity::Error,
            message: format!("{words} words, over its budget of {limit}"),
            note: Some(
                "Split each change over a budget into smaller changes, each with its own proposal."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }

    out
}

fn flush_note(
    rel_path: &str,
    source: &str,
    note_line: usize,
    note_words: usize,
    limit: usize,
    out: &mut Vec<Diagnostic>,
) {
    if note_words > limit {
        out.push(Diagnostic {
            rule_id: SPECS_BUDGET_RULE.to_owned(),
            path: rel_path.to_owned(),
            span: line_span(source, note_line),
            severity: Severity::Error,
            message: format!("evidence note has {note_words} words, over its budget of {limit}"),
            note: Some(
                "Split each change over a budget into smaller changes, each with its own proposal."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpecsBudgetOptions {
    proposal: Option<NonZeroUsize>,
    design: Option<NonZeroUsize>,
    tasks: Option<NonZeroUsize>,
    note: Option<NonZeroUsize>,
    spec: Option<NonZeroUsize>,
    research: Option<NonZeroUsize>,
}
