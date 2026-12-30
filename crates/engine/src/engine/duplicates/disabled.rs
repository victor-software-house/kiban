//! No-op `duplicates` runner compiled when the `duplicates` feature is off.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use kiban_core::{cache::DuplicateFragment, diagnostic::Diagnostic, error::KibanError, plan::Plan};
use kiban_syntax::{Tree, dynamic::LoadedDynamicGrammar, ignore::FileSuppressions, lang::Language};

use super::BaselineErrors;
use crate::checks::Selector;

/// Inert duplicate runner used when the `duplicates` feature is off.
#[derive(Debug)]
pub struct DuplicateRunner {
    sealed: (),
}

impl DuplicateRunner {
    /// Returns `Ok(None)` when the `duplicates` feature is not enabled.
    ///
    /// # Errors
    ///
    /// Never returns an error when disabled.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "matches the fallible signature when the `duplicates` feature is enabled"
    )]
    pub const fn from_plan(
        _plan: &Plan,
        _selectors: &[Selector],
    ) -> Result<Option<Self>, KibanError> {
        Ok(None)
    }

    /// Returns `false` when the `duplicates` feature is disabled.
    #[must_use]
    pub const fn accepts(&self, _lang: Language, _rel_path: &str) -> bool {
        let () = self.sealed;
        false
    }

    /// Returns `false` when the `duplicates` feature is disabled.
    #[must_use]
    pub const fn accepts_dynamic_path(&self, _rel_path: &str) -> bool {
        let () = self.sealed;
        false
    }

    /// Returns an empty fragment list when disabled.
    #[must_use]
    pub const fn extract(
        &self,
        _rel_path: &str,
        _lang: Language,
        _tree: &Tree,
        _source: &[u8],
        _suppressions: &FileSuppressions,
    ) -> Vec<DuplicateFragment> {
        let () = self.sealed;
        Vec::new()
    }

    /// Returns an empty fragment list when disabled.
    #[must_use]
    pub const fn extract_dynamic(
        &self,
        _rel_path: &str,
        _grammar: &LoadedDynamicGrammar,
        _tree: &Tree,
        _source: &[u8],
        _suppressions: &FileSuppressions,
    ) -> Vec<DuplicateFragment> {
        let () = self.sealed;
        Vec::new()
    }

    /// Returns an empty diagnostic list when disabled.
    #[must_use]
    pub(in crate::engine) const fn detect_buffer(
        &self,
        _rel_path: &str,
        _lang: Language,
        _tree: &Tree,
        _source: &[u8],
    ) -> Vec<Diagnostic> {
        let () = self.sealed;
        Vec::new()
    }

    /// Returns an empty diagnostic list when disabled.
    #[must_use]
    pub(in crate::engine) const fn detect_buffer_dynamic(
        &self,
        _rel_path: &str,
        _grammar: &LoadedDynamicGrammar,
        _tree: &Tree,
        _source: &[u8],
    ) -> Vec<Diagnostic> {
        let () = self.sealed;
        Vec::new()
    }

    /// Returns an empty diagnostic list when disabled.
    #[must_use]
    pub(in crate::engine) const fn detect_workspace(
        &self,
        _repo_root: &Path,
        _per_file: &BTreeMap<String, Vec<DuplicateFragment>>,
        _baseline_errors: BaselineErrors,
    ) -> Vec<Diagnostic> {
        let () = self.sealed;
        Vec::new()
    }

    /// Returns an empty diagnostic list when disabled.
    #[must_use]
    pub(in crate::engine) const fn detect_workspace_filtered(
        &self,
        _repo_root: &Path,
        _per_file: &BTreeMap<String, Vec<DuplicateFragment>>,
        _baseline_errors: BaselineErrors,
        _fan_in: &BTreeMap<String, usize>,
        _changed_paths: Option<&BTreeSet<String>>,
    ) -> Vec<Diagnostic> {
        let () = self.sealed;
        Vec::new()
    }
}

pub(in crate::engine) const fn is_duplicates_enabled(_plan: &Plan) -> bool {
    false
}

pub(in crate::engine) const fn strip_duplicate_suppressions(_suppressions: &mut FileSuppressions) {}
