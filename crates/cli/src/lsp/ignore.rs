//! Live `IgnoreStack` cache and subtree refresh helpers for `kiban lsp`.

use std::path::Path;

use kiban_core::{
    diagnostic::{Diagnostic as KibanDiagnostic, Span},
    plan::{NestedIgnoreOverride, Plan, Severity},
};
use kiban_engine::{
    ignore_eval::{INVALID_IGNORE_TAG_RULE, IgnoreStack, folder_for_file},
    task_queue::SuppressionSite,
};
use kiban_index::is_same_or_descendant;

/// Owns the session [`IgnoreStack`] and drops only changed subtrees when
/// nested ignore files change in `kiban lsp`.
pub(super) struct LspIgnoreState {
    stack: IgnoreStack,
    cli_override: NestedIgnoreOverride,
}

impl LspIgnoreState {
    /// Builds an [`LspIgnoreState`] from the loaded workspace plan and CLI
    /// overrides.
    pub(super) fn from_plan(plan: &Plan, cli_override: NestedIgnoreOverride) -> Self {
        let stack = build_stack(plan, &cli_override);
        Self {
            stack,
            cli_override,
        }
    }

    /// Returns the CLI nested-ignore override applied to every reloaded plan.
    pub(super) const fn cli_override(&self) -> &NestedIgnoreOverride {
        &self.cli_override
    }

    /// Rebuilds the root frame and drops all cached folder frames after a root
    /// `.kiban/init.luau` reload.
    pub(super) fn rebuild(&mut self, plan: &Plan) {
        self.stack = build_stack(plan, &self.cli_override);
    }

    /// Returns `true` when `rel_path` is a nested ignore file governed by the
    /// active config.
    pub(super) fn is_nested_ignore_path(&self, rel_path: &str) -> bool {
        self.stack.is_nested_ignore_path(rel_path)
    }

    /// Returns `true` when `rel_path` is ignored under deepest-wins rules,
    /// reusing cached folder frames without disk reads.
    pub(super) fn is_ignored(&mut self, repo_root: &Path, rel_path: &str) -> bool {
        match self.stack.is_path_ignored_cached(repo_root, rel_path) {
            Ok(ignored) => ignored,
            Err(_) => self.stack.evaluate_path_loaded(rel_path),
        }
    }

    /// Applies an edit (or clears a live text override) to the ignore file at
    /// `rel_path`, dropping only that folder and its child folders.
    ///
    /// Returns the reset folder path and any tag or reason findings on that
    /// ignore file.
    pub(super) fn on_nested_edit(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
        live_text: Option<String>,
    ) -> (String, Vec<KibanDiagnostic>) {
        let folder = folder_for_file(rel_path);
        let _ = self.stack.set_live_override(&folder, live_text);
        let diags = match self.stack.diagnostics_for_nested_file(repo_root, rel_path) {
            Ok(diags) => diags,
            Err(err) => vec![KibanDiagnostic {
                rule_id: INVALID_IGNORE_TAG_RULE.to_owned(),
                path: rel_path.to_owned(),
                severity: Severity::Error,
                span: Span {
                    line: 1,
                    column: 1,
                    end_line: 1,
                    end_column: 1,
                    byte_start: 0,
                    byte_end: 0,
                },
                message: err.to_string(),
                note: Some("fix the bad glob pattern in this ignore file".to_owned()),
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }],
        };
        (folder, diags)
    }

    /// Drops cached folder frames for `rel_path`'s folder and all child folders
    /// after an on-disk ignore file change, returning the reset folder path.
    pub(super) fn invalidate_on_disk_change(&mut self, rel_path: &str) -> String {
        let folder = folder_for_file(rel_path);
        let _ = self.stack.invalidate_subtree(&folder);
        folder
    }

    /// Returns [`SuppressionSite`] items for a single nested ignore file.
    pub(super) fn suppression_sites_for_nested_file(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
    ) -> Vec<SuppressionSite> {
        self.stack
            .suppression_sites_for_nested_file(repo_root, rel_path)
            .unwrap_or_default()
    }

    /// Returns `true` when `doc_rel_path` sits inside `folder` (at a
    /// path-segment boundary) and is not a nested ignore file itself.
    pub(super) fn doc_in_subtree(&self, doc_rel_path: &str, folder: &str) -> bool {
        if self.is_nested_ignore_path(doc_rel_path) {
            return false;
        }
        let doc_folder = folder_for_file(doc_rel_path);
        is_same_or_descendant(&doc_folder, folder)
    }
}

fn build_stack(plan: &Plan, cli_override: &NestedIgnoreOverride) -> IgnoreStack {
    let mut cfg = plan.ignore.clone();
    cfg.apply_nested_override(cli_override);
    IgnoreStack::new(cfg, &plan.repo.generated).unwrap_or_else(|_| IgnoreStack::empty())
}
