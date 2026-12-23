//! Background index warmup and cross-file clone pool for `kiban lsp`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, sync_channel};
use std::{fs, thread};

use kiban_core::cache::DuplicateFragment;
use kiban_core::diagnostic::Diagnostic as KibanDiagnostic;
use kiban_core::plan::Plan;
use kiban_engine::duplicates::DuplicateRunner;
use kiban_engine::files::{FileScope, discover_files};
use kiban_index::{IndexConfig, UpsertDelta, WorkspaceIndex, extract_file_entry};
use kiban_syntax::Parser;
use kiban_syntax::generated::{GeneratedFilterConfig, classify_generated};
use kiban_syntax::ignore::collect_suppressions_with_config;
use kiban_syntax::lang::Language;

/// Completed background warmup snapshot of workspace index and clone fragments.
pub(super) struct WarmupSnapshot {
    pub(super) index: WorkspaceIndex,
    pub(super) fragments: BTreeMap<String, Vec<DuplicateFragment>>,
}

/// Result of indexing one in-memory document buffer for peer checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BufferIndexOutcome {
    /// True when the parsed syntax tree contains at least one syntax error.
    pub(super) has_syntax_error: bool,
    /// Dual early-cutoff delta against the prior indexed revision.
    pub(super) delta: UpsertDelta,
}

/// Live workspace index and per-file clone fragment pool owned by `LspSession`.
pub(super) struct WorkspacePool {
    index: WorkspaceIndex,
    fragments: BTreeMap<String, Vec<DuplicateFragment>>,
    warmed: bool,
}

impl WorkspacePool {
    pub(super) fn new() -> Self {
        Self {
            index: WorkspaceIndex::new(),
            fragments: BTreeMap::new(),
            warmed: false,
        }
    }

    pub(super) const fn is_warmed(&self) -> bool {
        self.warmed
    }

    /// Merges a warmup snapshot while keeping open-buffer edits intact.
    pub(super) fn apply_warmup(&mut self, snapshot: WarmupSnapshot, open_paths: &BTreeSet<String>) {
        self.warmed = true;
        for entry in snapshot.index.entries() {
            if !open_paths.contains(&entry.path) {
                self.index.upsert_entry(entry.clone());
            }
        }
        for (path, frags) in snapshot.fragments {
            if !open_paths.contains(&path) {
                self.fragments.insert(path, frags);
            }
        }
    }

    /// Parses and indexes one in-memory buffer, updating its clone fragments
    /// unless `skip_fragments_on_error` is active and the tree has errors.
    pub(super) fn update_buffer(
        &mut self,
        plan: &Plan,
        runner: Option<&DuplicateRunner>,
        rel_path: &str,
        text: &str,
        skip_on_error: SyntaxErrorPolicy,
    ) -> Option<BufferIndexOutcome> {
        let bytes = text.as_bytes();
        if classify_generated(rel_path, bytes, &GeneratedFilterConfig::default()).is_some() {
            self.index.remove_file(rel_path);
            self.fragments.remove(rel_path);
            return None;
        }
        let lang = detect_language(rel_path, bytes)?;
        let mut parser = Parser::new();
        parser.set_language(&lang.grammar()).ok()?;
        let tree = parser.parse(bytes, None)?;
        let has_syntax_error = tree.root_node().has_error();
        if has_syntax_error && skip_on_error == SyntaxErrorPolicy::SkipPeers {
            return Some(BufferIndexOutcome {
                has_syntax_error: true,
                delta: UpsertDelta {
                    content_changed: true,
                    stub_changed: false,
                    dup_changed: false,
                },
            });
        }
        let entry = extract_file_entry(rel_path, lang, &tree, bytes, &IndexConfig::default());
        let delta = self.index.upsert_entry(entry);
        if let Some(dup_runner) = runner {
            let suppressions =
                collect_suppressions_with_config(rel_path, &tree, bytes, &plan.disable_config);
            let frags = dup_runner.extract(rel_path, lang, &tree, bytes, &suppressions);
            self.fragments.insert(rel_path.to_owned(), frags);
        } else {
            self.fragments.remove(rel_path);
        }
        Some(BufferIndexOutcome {
            has_syntax_error,
            delta,
        })
    }

    /// Restores a closed buffer from its on-disk bytes, or removes it if gone.
    pub(super) fn reload_from_disk(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        runner: Option<&DuplicateRunner>,
        rel_path: &str,
    ) {
        let full = repo_root.join(rel_path);
        let Ok(text) = fs::read_to_string(&full) else {
            self.index.remove_file(rel_path);
            self.fragments.remove(rel_path);
            return;
        };
        let _ = self.update_buffer(
            plan,
            runner,
            rel_path,
            &text,
            SyntaxErrorPolicy::IncludePeers,
        );
    }

    /// Computes workspace-wide clone diagnostics grouped by repository-relative
    /// file path.
    pub(super) fn detect_peer_clones(
        &self,
        repo_root: &Path,
        runner: &DuplicateRunner,
    ) -> BTreeMap<String, Vec<KibanDiagnostic>> {
        let all =
            runner.detect_workspace_with_fan_in(repo_root, &self.fragments, &BTreeMap::new(), None);
        let mut by_path: BTreeMap<String, Vec<KibanDiagnostic>> = BTreeMap::new();
        for diag in all {
            by_path.entry(diag.path.clone()).or_default().push(diag);
        }
        by_path
    }
}

/// Controls whether syntax-broken buffers update shared peer state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SyntaxErrorPolicy {
    SkipPeers,
    IncludePeers,
}

/// Spawns a background warmup thread that scans the workspace into a
/// [`WarmupSnapshot`] without blocking LSP `initialize`.
pub(super) fn spawn_warmup(repo_root: PathBuf, plan: Plan) -> Receiver<WarmupSnapshot> {
    let (tx, rx) = sync_channel(1);
    let _ = thread::Builder::new()
        .name("kiban-lsp-warmup".to_owned())
        .spawn(move || {
            let snapshot = build_warmup_snapshot(&repo_root, &plan);
            let _ = tx.send(snapshot);
        });
    rx
}

fn build_warmup_snapshot(repo_root: &Path, plan: &Plan) -> WarmupSnapshot {
    let mut index = WorkspaceIndex::new();
    let mut fragments = BTreeMap::new();
    let runner = DuplicateRunner::from_plan(plan, &[]).ok().flatten();
    let Ok(discovered) = discover_files(repo_root, &plan.repo.generated, &FileScope::All) else {
        return WarmupSnapshot { index, fragments };
    };
    let generated_cfg = GeneratedFilterConfig::default();
    let index_cfg = IndexConfig::default();
    let mut parser = Parser::new();

    for file in discovered {
        let Ok(bytes) = fs::read(&file.path) else {
            continue;
        };
        if classify_generated(&file.display_path, &bytes, &generated_cfg).is_some() {
            continue;
        }
        let Some(lang) = detect_language(&file.display_path, &bytes) else {
            continue;
        };
        if parser.set_language(&lang.grammar()).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(&bytes, None) else {
            continue;
        };
        let entry = extract_file_entry(&file.display_path, lang, &tree, &bytes, &index_cfg);
        index.upsert_entry(entry);
        if let Some(dup_runner) = runner.as_ref() {
            let suppressions = collect_suppressions_with_config(
                &file.display_path,
                &tree,
                &bytes,
                &plan.disable_config,
            );
            let frags = dup_runner.extract(&file.display_path, lang, &tree, &bytes, &suppressions);
            if !frags.is_empty() {
                fragments.insert(file.display_path, frags);
            }
        }
    }

    WarmupSnapshot { index, fragments }
}

fn detect_language(rel_path: &str, bytes: &[u8]) -> Option<Language> {
    let path = Path::new(rel_path);
    if let Some(lang) = Language::from_path(path) {
        return Some(lang);
    }
    if path.extension().is_none() {
        return Language::from_shebang(bytes);
    }
    None
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use kiban_core::plan::Plan;
    use kiban_syntax::lang::Language;

    use super::{SyntaxErrorPolicy, WorkspacePool, detect_language};

    #[test]
    fn workspace_pool_handles_syntax_errors_shebangs_and_missing_disk_files() {
        let mut pool = WorkspacePool::new();
        let plan = Plan::default();
        let broken = pool
            .update_buffer(
                &plan,
                None,
                "src/bad.rs",
                "pub fn broken( {",
                SyntaxErrorPolicy::SkipPeers,
            )
            .expect("broken outcome");
        assert!(
            broken.has_syntax_error && !broken.delta.dup_changed,
            "SkipPeers guards syntax errors"
        );
        let ok = pool
            .update_buffer(
                &plan,
                None,
                "src/ok.rs",
                "pub fn ok() -> i32 { 1 }",
                SyntaxErrorPolicy::IncludePeers,
            )
            .expect("valid outcome");
        assert!(!ok.has_syntax_error, "valid code parses cleanly");
        pool.reload_from_disk(
            Path::new("/nonexistent-kiban-dir"),
            &plan,
            None,
            "src/ok.rs",
        );
        assert_eq!(
            detect_language("bin/tool", b"#!/usr/bin/env bash\necho hi\n"),
            Some(Language::Bash),
            "shebang detects bash"
        );
    }
}
