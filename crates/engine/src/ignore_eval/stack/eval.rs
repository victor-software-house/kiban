//! Path checks and audit helpers for `IgnoreStack`.

use std::{path::Path, sync::atomic::Ordering};

use kiban_core::{
    diagnostic::{Diagnostic, Span, sort_diagnostics},
    error::KibanError,
};
use kiban_index::{is_same_or_descendant, normalize_folder_path};

use super::{FolderLoadMode, IgnoreAuditScope, IgnoreStack, ancestor_folders};
use crate::{
    ignore_eval::audit::{
        collect_audit_diagnostics, collect_frame_missing_reason_diags, folder_for_file,
        folder_in_audit_scope, normalize_rel_path,
    },
    task_queue::{SuppressionOrigin, SuppressionSite},
};

impl IgnoreStack {
    /// Loads the folder chain for `rel_path` and checks if it is ignored.
    ///
    /// # Errors
    ///
    /// Fails if a nested ignore file cannot be read or compiled.
    pub fn is_path_ignored_live(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
    ) -> Result<bool, KibanError> {
        let normalized = normalize_rel_path(rel_path);
        if self.is_nested_ignore_path(&normalized) {
            return Ok(false);
        }
        let folder = folder_for_file(&normalized);
        self.ensure_folder_chain(repo_root, &folder)?;
        Ok(self.evaluate_path_loaded(&normalized))
    }

    /// Checks if `rel_path` is ignored using cached folder frames.
    ///
    /// # Errors
    ///
    /// Fails if an uncached ignore file cannot be loaded.
    pub fn is_path_ignored_cached(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
    ) -> Result<bool, KibanError> {
        let normalized = normalize_rel_path(rel_path);
        if self.is_nested_ignore_path(&normalized) {
            return Ok(false);
        }
        let folder = folder_for_file(&normalized);
        self.ensure_folder_chain_with_mode(repo_root, &folder, FolderLoadMode::CachedFirst)?;
        Ok(self.evaluate_path_loaded(&normalized))
    }

    /// Checks `rel_path` against loaded frames and bumps rule hit counts.
    #[must_use]
    pub fn evaluate_path_loaded(&self, rel_path: &str) -> bool {
        let normalized = normalize_rel_path(rel_path);
        match (
            self.is_nested_ignore_path(&normalized),
            self.root_generated.is_match(&normalized),
        ) {
            (true, _) => return false,
            (false, true) => return true,
            (false, false) => {}
        }

        let mut ignored = false;
        for root_entry in &self.root_entries {
            for pat in &root_entry.patterns {
                if pat.matcher.is_match(&normalized) {
                    ignored = !pat.negated;
                    root_entry.hits.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        if !self.config.nested_enabled {
            return ignored;
        }

        let folder = folder_for_file(&normalized);
        for ancestor in ancestor_folders(&folder) {
            if !self.depth_allowed(&ancestor) {
                break;
            }
            let Some(Some(frame)) = self.cache.get_by_folder(&ancestor).map(|c| &c.frame) else {
                continue;
            };
            let Some(local_path) = local_path_in_folder(&normalized, &ancestor) else {
                continue;
            };
            for compiled_rule in &frame.rules {
                if compiled_rule.file_matcher.is_match(local_path) {
                    ignored = !compiled_rule.rule.negated;
                    compiled_rule.hits.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        ignored
    }

    /// Returns `true` when any loaded nested ignore file at or below `dir_rel`
    /// contains a `!` negation rule.
    #[must_use]
    pub fn has_descendant_negation(&self, dir_rel: &str) -> bool {
        let normalized = normalize_folder_path(dir_rel);
        self.folders_with_negations
            .iter()
            .any(|folder| is_same_or_descendant(folder, &normalized))
    }

    /// Returns `true` if `dir_rel` is ignored and has no negation rule.
    #[must_use]
    pub fn is_dir_prunable(&self, dir_rel: &str) -> bool {
        let normalized = normalize_folder_path(dir_rel);
        if normalized.is_empty()
            || self.has_root_negation
            || self.has_descendant_negation(&normalized)
            || self.has_ancestor_negation(&normalized)
        {
            return false;
        }
        self.evaluate_dir_ignored(&normalized)
    }

    /// Marks rules that pruned `dir_rel` as used so audits stay clean.
    pub(in crate::ignore_eval) fn record_pruned_dir(&self, dir_rel: &str) {
        let normalized = normalize_folder_path(dir_rel);
        let probe = format!("{normalized}/__kiban_probe__");
        for root_entry in &self.root_entries {
            for pat in &root_entry.patterns {
                if pat.matcher.is_match(&probe) {
                    root_entry.hits.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        if !self.config.nested_enabled {
            return;
        }
        let mut ancestors = ancestor_folders(&normalized);
        let _ = ancestors.pop();
        for ancestor in ancestors {
            if !self.depth_allowed(&ancestor) {
                break;
            }
            let Some(Some(frame)) = self.cache.get_by_folder(&ancestor).map(|c| &c.frame) else {
                continue;
            };
            let Some(local_dir) = local_path_in_folder(&normalized, &ancestor) else {
                continue;
            };
            for compiled_rule in &frame.rules {
                if compiled_rule.dir_matcher.is_match(local_dir) {
                    compiled_rule.hits.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    fn has_ancestor_negation(&self, dir_rel: &str) -> bool {
        self.folders_with_negations
            .iter()
            .any(|folder| is_same_or_descendant(dir_rel, folder))
    }

    /// Returns parse and reason diagnostics for one nested ignore file.
    ///
    /// # Errors
    ///
    /// Fails if the folder chain cannot be loaded or compiled.
    pub fn diagnostics_for_nested_file(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
    ) -> Result<Vec<Diagnostic>, KibanError> {
        let normalized = normalize_rel_path(rel_path);
        let folder = folder_for_file(&normalized);
        self.ensure_folder_chain(repo_root, &folder)?;
        let Some(Some(frame)) = self.cache.get_by_folder(&folder).map(|c| &c.frame) else {
            return Ok(Vec::new());
        };
        let mut diags = frame.parse_diagnostics.clone();
        collect_frame_missing_reason_diags(frame, &self.config, &mut diags);
        sort_diagnostics(&mut diags);
        Ok(diags)
    }

    /// Collects audit diagnostics across root and loaded nested frames.
    #[must_use]
    pub fn audit_diagnostics(&self, scope: IgnoreAuditScope<'_>) -> Vec<Diagnostic> {
        collect_audit_diagnostics(&self.config, &self.root_entries, &self.cache, scope)
    }

    /// Collects [`SuppressionSite`] items for root and loaded nested rules.
    #[must_use]
    pub fn suppression_sites(
        &self,
        scope: IgnoreAuditScope<'_>,
        root_config_path: &str,
    ) -> Vec<SuppressionSite> {
        let mut sites = Vec::new();
        let root_span = Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        };
        for root_entry in &self.root_entries {
            sites.push(SuppressionSite::new(
                SuppressionOrigin::RootIgnore,
                root_config_path.to_owned(),
                root_span,
                root_entry.entry.paths.clone(),
                root_entry.entry.task.clone(),
            ));
        }
        if self.config.nested_enabled {
            for folder in self.cache.folder_paths() {
                let Some(Some(frame)) = self.cache.get_by_folder(folder).map(|c| &c.frame) else {
                    continue;
                };
                if !folder_in_audit_scope(folder, &frame.file_path, scope) {
                    continue;
                }
                for compiled in &frame.rules {
                    sites.push(SuppressionSite {
                        origin: SuppressionOrigin::NestedIgnore,
                        path: frame.file_path.clone(),
                        span: compiled.rule.span,
                        targets: vec![compiled.rule.raw_pattern.clone()],
                        task: compiled.rule.meta.task.clone(),
                    });
                }
            }
        }
        sites
    }

    /// Collects [`SuppressionSite`] items for one nested ignore file.
    ///
    /// # Errors
    ///
    /// Fails if the folder chain cannot be loaded or compiled.
    pub fn suppression_sites_for_nested_file(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
    ) -> Result<Vec<SuppressionSite>, KibanError> {
        let normalized = normalize_rel_path(rel_path);
        let folder = folder_for_file(&normalized);
        self.ensure_folder_chain(repo_root, &folder)?;
        let Some(Some(frame)) = self.cache.get_by_folder(&folder).map(|c| &c.frame) else {
            return Ok(Vec::new());
        };
        Ok(frame
            .rules
            .iter()
            .map(|compiled| SuppressionSite {
                origin: SuppressionOrigin::NestedIgnore,
                path: frame.file_path.clone(),
                span: compiled.rule.span,
                targets: vec![compiled.rule.raw_pattern.clone()],
                task: compiled.rule.meta.task.clone(),
            })
            .collect())
    }

    fn evaluate_dir_ignored(&self, dir_rel: &str) -> bool {
        let probe = format!("{dir_rel}/__kiban_probe__");
        if self.root_generated.is_match(&probe) {
            return true;
        }
        let mut ignored = false;
        for root_entry in &self.root_entries {
            for pat in &root_entry.patterns {
                if pat.matcher.is_match(&probe) {
                    ignored = !pat.negated;
                }
            }
        }

        if self.config.nested_enabled {
            let mut ancestors = ancestor_folders(dir_rel);
            let _ = ancestors.pop();
            for ancestor in ancestors {
                if !self.depth_allowed(&ancestor) {
                    break;
                }
                let Some(Some(frame)) = self.cache.get_by_folder(&ancestor).map(|c| &c.frame)
                else {
                    continue;
                };
                let Some(local_dir) = local_path_in_folder(dir_rel, &ancestor) else {
                    continue;
                };
                for compiled_rule in &frame.rules {
                    if compiled_rule.dir_matcher.is_match(local_dir) {
                        ignored = !compiled_rule.rule.negated;
                    }
                }
            }
        }
        ignored
    }
}

fn local_path_in_folder<'a>(rel_path: &'a str, folder: &str) -> Option<&'a str> {
    if folder.is_empty() {
        return Some(rel_path);
    }
    rel_path
        .strip_prefix(folder)
        .and_then(|rest| rest.strip_prefix('/'))
}
