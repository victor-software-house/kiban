//! Engine bridge for `kiban-duplicates` clone checks.

use std::collections::BTreeMap;
use std::path::Path;

use globset::GlobSet;
use kiban_core::cache::DuplicateFragment;
use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::Plan;
use kiban_duplicates::{
    DUPLICATES_RULE, DuplicateConfig, DuplicateOptions, detect_duplicates, detect_in_buffer,
    extract_fragments, profile_for,
};
use kiban_syntax::Tree;
use kiban_syntax::ignore::FileSuppressions;
use kiban_syntax::lang::Language;

use crate::checks::{Selector, pack_or_selector_active, parse_rule_config, rule_selected};
use crate::files::compile_glob_set;
use crate::structure::load_baseline;

const DUPLICATES_PACKS: &[&str] = &[
    "@std/core",
    "core",
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
    "rust-crate",
    "rust-workspace",
    "@std/bun",
    "bun",
    "@std/go",
    "go",
    "@std/swift",
    "swift",
    "@std/shell",
    "shell",
    "@std/nix",
    "nix",
    "@std/luau",
    "luau",
];

/// Compiled `duplicates` rule settings and exclusion globs.
#[derive(Debug)]
pub(super) struct DuplicateRunner {
    config: DuplicateConfig,
    exclude: Option<GlobSet>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BaselineErrors {
    Emit,
    Skip,
}

impl DuplicateRunner {
    pub(super) fn from_plan(
        plan: &Plan,
        selectors: &[Selector],
    ) -> Result<Option<Self>, KibanError> {
        let active = pack_or_selector_active(plan, selectors, DUPLICATES_PACKS, DUPLICATES_RULE)
            && rule_selected(plan, selectors, DUPLICATES_RULE);
        if !active {
            return Ok(None);
        }
        let opts: DuplicateOptions = parse_rule_config(plan, DUPLICATES_RULE)?;
        let config = DuplicateConfig::from_options(opts)?;
        let exclude = if config.exclude.is_empty() {
            None
        } else {
            Some(compile_glob_set(&config.exclude)?)
        };
        Ok(Some(Self { config, exclude }))
    }

    pub(super) fn accepts(&self, lang: Language, rel_path: &str) -> bool {
        profile_for(lang).is_some()
            && self
                .exclude
                .as_ref()
                .is_none_or(|globs| !globs.is_match(rel_path))
    }

    pub(super) fn extract(
        &self,
        rel_path: &str,
        lang: Language,
        tree: &Tree,
        source: &[u8],
        suppressions: &FileSuppressions,
    ) -> Vec<DuplicateFragment> {
        if !self.accepts(lang, rel_path) {
            return Vec::new();
        }
        let mut frags = extract_fragments(rel_path, lang, tree, source, &self.config);
        frags.retain(|frag| !is_line_suppressed(suppressions, frag.span.line));
        frags
    }

    pub(super) fn detect_workspace(
        &self,
        repo_root: &Path,
        per_file: &BTreeMap<String, Vec<DuplicateFragment>>,
        baseline_errors: BaselineErrors,
    ) -> Vec<Diagnostic> {
        let mut baseline_diags = Vec::new();
        let baseline = load_baseline(repo_root, &mut baseline_diags);
        let slices: Vec<(&str, &[DuplicateFragment])> = per_file
            .iter()
            .map(|(path, frags)| (path.as_str(), frags.as_slice()))
            .collect();
        let mut out = detect_duplicates(&slices, &self.config, &baseline.duplicates);
        if baseline_errors == BaselineErrors::Emit {
            out.extend(baseline_diags);
        }
        out
    }

    pub(super) fn detect_buffer(
        &self,
        rel_path: &str,
        lang: Language,
        tree: &Tree,
        source: &[u8],
    ) -> Vec<Diagnostic> {
        if !self.accepts(lang, rel_path) {
            return Vec::new();
        }
        detect_in_buffer(rel_path, lang, tree, source, &self.config)
    }
}

pub(super) fn is_duplicates_enabled(plan: &Plan) -> bool {
    pack_or_selector_active(plan, &[], DUPLICATES_PACKS, DUPLICATES_RULE)
        && rule_selected(plan, &[], DUPLICATES_RULE)
}

/// Drops `duplicates` entries so per-file ignore checks skip them.
pub(super) fn strip_duplicate_suppressions(suppressions: &mut FileSuppressions) {
    for entry in &mut suppressions.entries {
        entry.rule_ids.retain(|id| id != DUPLICATES_RULE);
    }
    suppressions
        .entries
        .retain(|entry| !entry.rule_ids.is_empty());
}

fn is_line_suppressed(suppressions: &FileSuppressions, line: usize) -> bool {
    suppressions.entries.iter().any(|entry| {
        entry.target_line == line && entry.rule_ids.iter().any(|id| id == DUPLICATES_RULE)
    })
}
