//! Engine bridge for `kiban-duplicates` three-tier clone checks.

#[cfg(feature = "duplicates")]
mod impl_enabled {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };

    use globset::GlobSet;
    use kiban_core::{
        cache::DuplicateFragment,
        diagnostic::Diagnostic,
        error::KibanError,
        pack::CODE_PACKS,
        plan::{Plan, Severity},
    };
    use kiban_duplicates::{
        DUPLICATES_RULE, DuplicateConfig, detect_duplicates_with_fan_in, detect_in_buffer,
        detect_in_buffer_for_dynamic, extract_fragments, extract_fragments_for_dynamic,
        profile_for,
    };
    use kiban_syntax::{
        Parser, Tree, dynamic::LoadedDynamicGrammar, ignore::FileSuppressions, lang::Language,
    };

    use super::BaselineErrors;
    use crate::{
        checks::{Selector, pack_or_selector_active, rule_selected},
        files::compile_glob_set,
        structure::load_baseline,
    };

    /// Compiled `duplicates` rule settings and exclusion globs.
    #[derive(Debug)]
    pub struct DuplicateRunner {
        config: DuplicateConfig,
        exclude: Option<GlobSet>,
    }

    impl DuplicateRunner {
        /// Compiles a [`DuplicateRunner`] from `plan` when the `duplicates`
        /// rule is enabled for `selectors`.
        ///
        /// # Errors
        ///
        /// Returns [`KibanError::Plan`] when the `duplicates` override or
        /// exclude globs are invalid.
        pub fn from_plan(plan: &Plan, selectors: &[Selector]) -> Result<Option<Self>, KibanError> {
            let active = pack_or_selector_active(plan, selectors, CODE_PACKS, DUPLICATES_RULE)
                && rule_selected(plan, selectors, DUPLICATES_RULE);
            if !active {
                return Ok(None);
            }
            let mut config = match plan.overrides.get(DUPLICATES_RULE) {
                Some(val) => DuplicateConfig::from_json_override(val)?,
                None => DuplicateConfig::default(),
            };
            if plan.is_strict() && config.tier3_severity.is_none() {
                config.tier3_severity = Some(Severity::Error);
            }
            let exclude = if config.exclude.is_empty() {
                None
            } else {
                Some(compile_glob_set(&config.exclude)?)
            };
            Ok(Some(Self { config, exclude }))
        }

        /// Returns `true` when `lang` and `rel_path` participate in clone
        /// checks.
        #[must_use]
        pub fn accepts(&self, lang: Language, rel_path: &str) -> bool {
            profile_for(lang).is_some() && self.accepts_dynamic_path(rel_path)
        }

        /// Returns `true` when a dynamic-grammar file at `rel_path` is not
        /// excluded from clone checks.
        #[must_use]
        pub fn accepts_dynamic_path(&self, rel_path: &str) -> bool {
            self.exclude
                .as_ref()
                .is_none_or(|globs| !globs.is_match(rel_path))
        }

        /// Extracts unsuppressed clone fragments from one parsed file.
        #[must_use]
        pub fn extract(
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

        /// Extracts unsuppressed clone fragments from one parsed
        /// dynamic-grammar file using its `.kiban/init.luau` profile.
        #[must_use]
        pub fn extract_dynamic(
            &self,
            rel_path: &str,
            grammar: &LoadedDynamicGrammar,
            tree: &Tree,
            source: &[u8],
            suppressions: &FileSuppressions,
        ) -> Vec<DuplicateFragment> {
            if !self.accepts_dynamic_path(rel_path) {
                return Vec::new();
            }
            let mut frags =
                extract_fragments_for_dynamic(rel_path, grammar, tree, source, &self.config);
            frags.retain(|frag| !is_line_suppressed(suppressions, frag.span.line));
            frags
        }

        pub(in crate::engine) fn detect_workspace(
            &self,
            repo_root: &Path,
            per_file: &BTreeMap<String, Vec<DuplicateFragment>>,
            baseline_errors: BaselineErrors,
        ) -> Vec<Diagnostic> {
            self.detect_workspace_filtered(
                repo_root,
                per_file,
                baseline_errors,
                &BTreeMap::new(),
                None,
            )
        }

        /// Runs three-tier workspace clone checks with optional caller fan-in
        /// rankings and optional `--changed` path filter.
        #[must_use]
        pub fn detect_workspace_with_fan_in(
            &self,
            repo_root: &Path,
            per_file: &BTreeMap<String, Vec<DuplicateFragment>>,
            fan_in_by_symbol: &BTreeMap<String, usize>,
            changed_only: Option<&BTreeSet<String>>,
        ) -> Vec<Diagnostic> {
            self.detect_workspace_filtered(
                repo_root,
                per_file,
                BaselineErrors::Skip,
                fan_in_by_symbol,
                changed_only,
            )
        }

        pub(in crate::engine) fn detect_workspace_filtered(
            &self,
            repo_root: &Path,
            per_file: &BTreeMap<String, Vec<DuplicateFragment>>,
            baseline_errors: BaselineErrors,
            fan_in_by_symbol: &BTreeMap<String, usize>,
            changed_only: Option<&BTreeSet<String>>,
        ) -> Vec<Diagnostic> {
            let slices: Vec<(&str, &[DuplicateFragment])> = per_file
                .iter()
                .map(|(path, frags)| (path.as_str(), frags.as_slice()))
                .collect();
            self.detect_workspace_slices(
                repo_root,
                &slices,
                baseline_errors,
                fan_in_by_symbol,
                changed_only,
            )
        }

        fn detect_workspace_slices(
            &self,
            repo_root: &Path,
            slices: &[(&str, &[DuplicateFragment])],
            baseline_errors: BaselineErrors,
            fan_in_by_symbol: &BTreeMap<String, usize>,
            changed_only: Option<&BTreeSet<String>>,
        ) -> Vec<Diagnostic> {
            let mut baseline_diags = Vec::new();
            let baseline = load_baseline(repo_root, &mut baseline_diags);
            let mut out = detect_duplicates_with_fan_in(
                slices,
                &self.config,
                &baseline.duplicates,
                fan_in_by_symbol,
            );
            if let Some(changed) = changed_only {
                out.retain(|diag| {
                    changed.contains(&diag.path)
                        || diag.related.iter().any(|rel| changed.contains(&rel.path))
                });
            }
            if baseline_errors == BaselineErrors::Emit {
                out.extend(baseline_diags);
            }
            out
        }

        pub(in crate::engine) fn detect_buffer(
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

        pub(in crate::engine) fn detect_buffer_dynamic(
            &self,
            rel_path: &str,
            grammar: &LoadedDynamicGrammar,
            tree: &Tree,
            source: &[u8],
        ) -> Vec<Diagnostic> {
            if !self.accepts_dynamic_path(rel_path) {
                return Vec::new();
            }
            detect_in_buffer_for_dynamic(rel_path, grammar, tree, source, &self.config)
        }

        /// Builds a [`DuplicateRunner`] to check snippet clones even when no
        /// repo packs are set.
        ///
        /// # Errors
        ///
        /// Returns [`KibanError::Plan`] when the `duplicates` override or
        /// exclude globs are invalid.
        pub fn from_plan_or_default(plan: &Plan) -> Result<Self, KibanError> {
            let mut config = match plan.overrides.get(DUPLICATES_RULE) {
                Some(val) => DuplicateConfig::from_json_override(val)?,
                None => DuplicateConfig::default(),
            };
            if plan.is_strict() && config.tier3_severity.is_none() {
                config.tier3_severity = Some(Severity::Error);
            }
            let exclude = if config.exclude.is_empty() {
                None
            } else {
                Some(compile_glob_set(&config.exclude)?)
            };
            Ok(Self { config, exclude })
        }

        fn extract_snippet_fragments(
            &self,
            virtual_path: &str,
            lang: Language,
            snippet: &str,
        ) -> Vec<DuplicateFragment> {
            let mut parser = Parser::new();
            lang.try_grammar()
                .filter(|grammar| parser.set_language(grammar).is_ok())
                .and_then(|_| parser.parse(snippet, None))
                .map_or_default(|snippet_tree| {
                    extract_fragments(
                        virtual_path,
                        lang,
                        &snippet_tree,
                        snippet.as_bytes(),
                        &self.config,
                    )
                })
        }

        /// Previews cross-file clone matches for a proposed code snippet
        /// against indexed workspace files.
        #[must_use]
        pub fn preview_snippet_clones(
            &self,
            repo_root: &Path,
            target_rel: &str,
            lang: Language,
            snippet: &str,
            workspace_files: &[(String, Language, Vec<u8>)],
        ) -> Vec<Diagnostic> {
            let virtual_path = format!("__preflight__/{target_rel}");
            let mut parser = Parser::new();
            let Some(snippet_frags) =
                Some(self.extract_snippet_fragments(&virtual_path, lang, snippet))
                    .filter(|frags| !frags.is_empty())
                    .filter(|_| {
                        lang.try_grammar()
                            .is_some_and(|grammar| parser.set_language(&grammar).is_ok())
                    })
            else {
                return Vec::new();
            };

            let mut per_file: BTreeMap<String, Vec<DuplicateFragment>> = BTreeMap::new();
            per_file.insert(virtual_path.clone(), snippet_frags);

            for (path, file_lang, bytes) in workspace_files {
                if *file_lang != lang || path == target_rel || !self.accepts(*file_lang, path) {
                    continue;
                }
                if let Some(tree) = parser.parse(bytes, None) {
                    let frags = extract_fragments(path, *file_lang, &tree, bytes, &self.config);
                    if !frags.is_empty() {
                        per_file.insert(path.clone(), frags);
                    }
                }
            }

            let changed = BTreeSet::from([virtual_path]);
            self.detect_workspace_filtered(
                repo_root,
                &per_file,
                BaselineErrors::Skip,
                &BTreeMap::new(),
                Some(&changed),
            )
        }

        /// Previews cross-file clone matches for a proposed code snippet
        /// against cached workspace fragments.
        #[must_use]
        pub fn preview_snippet_clones_from_fragments(
            &self,
            repo_root: &Path,
            target_rel: &str,
            lang: Language,
            snippet: &str,
            cached_fragments: &BTreeMap<String, Vec<DuplicateFragment>>,
        ) -> Vec<Diagnostic> {
            const MAX_PREFLIGHT_FRAGMENT_FILES: usize = 64;

            let virtual_path = format!("__preflight__/{target_rel}");
            let snippet_frags = self.extract_snippet_fragments(&virtual_path, lang, snippet);
            if snippet_frags.is_empty() {
                return Vec::new();
            }

            let lang_key = lang.as_str();
            let snippet_digests: BTreeSet<&str> = snippet_frags
                .iter()
                .map(|frag| frag.digest.as_str())
                .collect();
            let snippet_stmts: BTreeSet<u64> = snippet_frags
                .iter()
                .flat_map(|frag| frag.stmt_hashes.iter().copied())
                .collect();
            let snippet_subtrees: BTreeSet<u64> = snippet_frags
                .iter()
                .flat_map(|frag| frag.subtree_hashes.iter().copied())
                .collect();

            let mut ranked: Vec<((bool, usize), &str, &[DuplicateFragment])> = cached_fragments
                .iter()
                .filter(|(path, frags)| {
                    path.as_str() != target_rel
                        && !frags.is_empty()
                        && self.accepts(lang, path)
                        && frags.iter().any(|frag| frag.language == lang_key)
                })
                .filter_map(|(path, frags)| {
                    let score = frags
                        .iter()
                        .filter(|frag| frag.language == lang_key)
                        .map(|frag| {
                            let has_digest = snippet_digests.contains(frag.digest.as_str());
                            let stmt_hits = frag
                                .stmt_hashes
                                .iter()
                                .filter(|hash| snippet_stmts.contains(hash))
                                .count()
                                * 2;
                            let subtree_hits = frag
                                .subtree_hashes
                                .iter()
                                .filter(|hash| snippet_subtrees.contains(hash))
                                .count();
                            (has_digest, stmt_hits + subtree_hits)
                        })
                        .max()
                        .unwrap_or((false, 0));
                    (score.0 || score.1 > 0).then_some((score, path.as_str(), frags.as_slice()))
                })
                .collect();
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
            ranked.truncate(MAX_PREFLIGHT_FRAGMENT_FILES);
            if ranked.is_empty() {
                Vec::new()
            } else {
                let mut slices: Vec<(&str, &[DuplicateFragment])> =
                    Vec::with_capacity(ranked.len() + 1);
                for (_, path, frags) in ranked {
                    slices.push((path, frags));
                }
                slices.push((virtual_path.as_str(), snippet_frags.as_slice()));

                let changed = BTreeSet::from([virtual_path.clone()]);
                self.detect_workspace_slices(
                    repo_root,
                    &slices,
                    BaselineErrors::Skip,
                    &BTreeMap::new(),
                    Some(&changed),
                )
            }
        }
    }

    pub(in crate::engine) fn is_duplicates_enabled(plan: &Plan) -> bool {
        pack_or_selector_active(plan, &[], CODE_PACKS, DUPLICATES_RULE)
            && rule_selected(plan, &[], DUPLICATES_RULE)
    }

    /// Drops `duplicates` entries so per-file ignore checks skip them.
    pub(in crate::engine) fn strip_duplicate_suppressions(suppressions: &mut FileSuppressions) {
        for entry in &mut suppressions.entries {
            entry.rule_ids.retain(|id| id != DUPLICATES_RULE);
        }
        suppressions
            .entries
            .retain(|entry| !entry.rule_ids.is_empty());
    }

    fn is_line_suppressed(suppressions: &FileSuppressions, line: usize) -> bool {
        suppressions.entries.iter().any(|entry| {
            entry.covers_line(line) && entry.rule_ids.iter().any(|id| id == DUPLICATES_RULE)
        })
    }
}

#[cfg(not(feature = "duplicates"))]
mod impl_disabled {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };

    use kiban_core::{
        cache::DuplicateFragment, diagnostic::Diagnostic, error::KibanError, plan::Plan,
    };
    use kiban_syntax::{
        Tree, dynamic::LoadedDynamicGrammar, ignore::FileSuppressions, lang::Language,
    };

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

    pub(in crate::engine) const fn strip_duplicate_suppressions(
        _suppressions: &mut FileSuppressions,
    ) {
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BaselineErrors {
    Emit,
    Skip,
}

#[cfg(not(feature = "duplicates"))]
pub use self::impl_disabled::DuplicateRunner;
#[cfg(not(feature = "duplicates"))]
pub(super) use self::impl_disabled::{is_duplicates_enabled, strip_duplicate_suppressions};
#[cfg(feature = "duplicates")]
pub use self::impl_enabled::DuplicateRunner;
#[cfg(feature = "duplicates")]
pub(super) use self::impl_enabled::{is_duplicates_enabled, strip_duplicate_suppressions};
