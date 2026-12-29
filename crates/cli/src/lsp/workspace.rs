//! Background index warmup and cross-file clone pool for `kiban lsp`.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, sync_channel},
    thread::Builder,
    time::SystemTime,
};

use kiban_arch::StubEdgeCache;
use kiban_core::{cache::DuplicateFragment, diagnostic::Diagnostic as KibanDiagnostic, plan::Plan};
use kiban_duplicates::{CloneCluster, detect_clone_clusters};
use kiban_engine::{
    duplicates::DuplicateRunner, files::FileScope, ignore_eval::discover_and_filter_files,
};
use kiban_index::{IndexConfig, UpsertDelta, WorkspaceIndex, extract_file_entry};
use kiban_syntax::{
    Parser,
    dynamic::{DynamicGrammarRegistry, LoadedDynamicGrammar},
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::collect_suppressions_with_syntax,
    lang::{Language, LanguageId},
};

use crate::commands::refactor::resolve_duplicate_config;

/// Cached file time and byte length for closed files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DiskStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn read_disk_stamp(path: &Path) -> Option<DiskStamp> {
    let meta = fs::metadata(path).ok()?;
    meta.is_file().then(|| DiskStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

/// Completed background warmup snapshot of workspace index and clone fragments.
pub(super) struct WarmupSnapshot {
    pub(super) index: WorkspaceIndex,
    pub(super) fragments: BTreeMap<String, Vec<DuplicateFragment>>,
    pub(super) markdown_paths: Vec<String>,
    pub(super) disk_stamps: BTreeMap<String, DiskStamp>,
    pub(super) skipped_paths: Vec<String>,
}

/// Result of indexing one in-memory document buffer for peer checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BufferIndexOutcome {
    /// True when the parsed syntax tree contains at least one syntax error.
    pub(super) has_syntax_error: bool,
    /// Dual early-cutoff delta against the prior indexed revision.
    pub(super) delta: UpsertDelta,
}

/// Ignore visibility of a candidate Markdown path for [`WorkspacePool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkdownVisibility {
    Active,
    Ignored,
}

/// Live workspace index and per-file clone fragment pool owned by `LspSession`.
pub(super) struct WorkspacePool {
    index: WorkspaceIndex,
    fragments: BTreeMap<String, Vec<DuplicateFragment>>,
    indexed_sources: BTreeMap<String, String>,
    disk_stamps: BTreeMap<String, DiskStamp>,
    missing_paths: BTreeSet<String>,
    markdown_paths: BTreeSet<String>,
    edge_cache: StubEdgeCache,
    warmed: bool,
}

impl WorkspacePool {
    pub(super) fn new() -> Self {
        Self {
            index: WorkspaceIndex::new(),
            fragments: BTreeMap::new(),
            indexed_sources: BTreeMap::new(),
            disk_stamps: BTreeMap::new(),
            missing_paths: BTreeSet::new(),
            markdown_paths: BTreeSet::new(),
            edge_cache: StubEdgeCache::default(),
            warmed: false,
        }
    }

    pub(super) const fn is_warmed(&self) -> bool {
        self.warmed
    }

    pub(super) const fn index(&self) -> &WorkspaceIndex {
        &self.index
    }

    /// Returns cached workspace Markdown paths collected during warmup.
    pub(super) fn markdown_paths(&self) -> Vec<String> {
        self.markdown_paths.iter().cloned().collect()
    }

    /// Keeps cached Markdown paths fresh on open, save, close, and file events.
    pub(super) fn sync_markdown_path(
        &mut self,
        repo_root: &Path,
        rel_path: &str,
        visibility: MarkdownVisibility,
    ) {
        let is_md = Path::new(rel_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
        if !is_md {
            return;
        }
        if visibility == MarkdownVisibility::Active && repo_root.join(rel_path).is_file() {
            self.markdown_paths.insert(rel_path.to_owned());
        } else {
            self.markdown_paths.remove(rel_path);
        }
    }

    /// Returns the last cleanly indexed source text for an open buffer.
    pub(super) fn indexed_source(&self, rel_path: &str) -> Option<&str> {
        self.indexed_sources.get(rel_path).map(String::as_str)
    }

    /// Returns the map of cleanly indexed open-buffer sources and the session
    /// content-hashed import edge cache for graph construction.
    pub(super) const fn graph_inputs(&mut self) -> (&BTreeMap<String, String>, &mut StubEdgeCache) {
        (&self.indexed_sources, &mut self.edge_cache)
    }

    /// Merges a warmup snapshot while keeping open-buffer edits intact.
    pub(super) fn apply_warmup(&mut self, snapshot: WarmupSnapshot, open_paths: &BTreeSet<String>) {
        self.warmed = true;
        self.markdown_paths = snapshot.markdown_paths.into_iter().collect();
        for entry in snapshot.index.entries() {
            if !open_paths.contains(&entry.path) {
                self.missing_paths.remove(&entry.path);
                self.index.upsert_entry(entry.clone());
            }
        }
        for (path, frags) in snapshot.fragments {
            if !open_paths.contains(&path) {
                self.fragments.insert(path, frags);
            }
        }
        for (path, stamp) in snapshot.disk_stamps {
            if !open_paths.contains(&path) {
                self.disk_stamps.insert(path, stamp);
            }
        }
        for path in snapshot.skipped_paths {
            if !open_paths.contains(&path) && self.index.get_by_path(&path).is_none() {
                self.missing_paths.insert(path);
            }
        }
    }

    /// Parses and indexes one in-memory buffer, updating its clone fragments
    /// unless `skip_fragments_on_error` is active and the tree has errors.
    pub(super) fn update_buffer(
        &mut self,
        plan: &Plan,
        runner: Option<&DuplicateRunner>,
        dynamic_grammars: &DynamicGrammarRegistry,
        rel_path: &str,
        text: &str,
        skip_on_error: SyntaxErrorPolicy,
    ) -> Option<BufferIndexOutcome> {
        let bytes = text.as_bytes();
        if classify_generated(rel_path, bytes, &GeneratedFilterConfig::default()).is_some() {
            self.index.remove_file(rel_path);
            self.fragments.remove(rel_path);
            self.indexed_sources.remove(rel_path);
            return None;
        }
        let lang = detect_language(rel_path, bytes, dynamic_grammars)?;
        let grammar = dynamic_grammars.language_for_id(&lang)?;
        let mut parser = Parser::new();
        parser.set_language(&grammar).ok()?;
        let tree = parser.parse(bytes, None)?;
        let has_syntax_error = tree.root_node().has_error();
        if has_syntax_error && skip_on_error == SyntaxErrorPolicy::SkipPeers {
            Some(BufferIndexOutcome {
                has_syntax_error: true,
                delta: UpsertDelta {
                    content_changed: true,
                    stub_changed: false,
                    dup_changed: false,
                },
            })
        } else {
            let idx_cfg = IndexConfig::from_dynamic_registry(dynamic_grammars);
            let entry = extract_file_entry(rel_path, lang.clone(), &tree, bytes, &idx_cfg);
            let delta = self.index.upsert_entry(entry);
            if let Some(dup_runner) = runner {
                let syntax = dynamic_grammars.comment_syntax_for(&lang);
                let suppressions = collect_suppressions_with_syntax(
                    rel_path,
                    &tree,
                    bytes,
                    &plan.disable_config,
                    syntax,
                );
                let frags = match &lang {
                    LanguageId::Builtin(builtin) => {
                        dup_runner.extract(rel_path, *builtin, &tree, bytes, &suppressions)
                    }
                    LanguageId::Dynamic(name) => {
                        dynamic_grammars.get(name).map_or_else(Vec::new, |loaded| {
                            dup_runner.extract_dynamic(
                                rel_path,
                                loaded,
                                &tree,
                                bytes,
                                &suppressions,
                            )
                        })
                    }
                };
                self.fragments.insert(rel_path.to_owned(), frags);
            } else {
                self.fragments.remove(rel_path);
            }
            self.missing_paths.remove(rel_path);
            self.indexed_sources
                .insert(rel_path.to_owned(), text.to_owned());
            Some(BufferIndexOutcome {
                has_syntax_error,
                delta,
            })
        }
    }

    /// Removes a path from the workspace index, clone pool, and edge cache.
    pub(super) fn remove_file(&mut self, rel_path: &str) {
        self.index.remove_file(rel_path);
        self.fragments.remove(rel_path);
        self.indexed_sources.remove(rel_path);
        self.disk_stamps.remove(rel_path);
        self.missing_paths.remove(rel_path);
        self.edge_cache.invalidate(rel_path);
    }

    /// Drops cached disk stamps for skipped paths so grammar updates re-check
    /// them.
    pub(super) fn retry_skipped_files(&mut self) {
        for path in &self.missing_paths {
            self.disk_stamps.remove(path);
        }
    }

    /// Refreshes closed files whose disk stamp changed.
    pub(super) fn refresh_closed_files_from_disk(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        runner: Option<&DuplicateRunner>,
        dynamic_grammars: &DynamicGrammarRegistry,
        open_paths: &BTreeSet<String>,
    ) {
        let mut candidates: BTreeMap<String, Option<[u8; 32]>> = self
            .index
            .entries()
            .filter(|entry| {
                !self.indexed_sources.contains_key(&entry.path) && !open_paths.contains(&entry.path)
            })
            .map(|entry| (entry.path.clone(), Some(entry.content_hash)))
            .collect();
        for missing in &self.missing_paths {
            if !self.indexed_sources.contains_key(missing) && !open_paths.contains(missing) {
                candidates.entry(missing.clone()).or_insert(None);
            }
        }
        for (rel_path, cached_hash) in candidates {
            let full = repo_root.join(&rel_path);
            let Some(stamp) = read_disk_stamp(&full) else {
                self.remove_file(&rel_path);
                self.missing_paths.insert(rel_path);
                continue;
            };
            if self.disk_stamps.get(&rel_path) == Some(&stamp) {
                continue;
            }
            let Ok(bytes) = fs::read(&full) else {
                self.remove_file(&rel_path);
                self.missing_paths.insert(rel_path);
                continue;
            };
            if cached_hash.is_some_and(|hash| blake3::hash(&bytes).as_bytes() == &hash) {
                self.disk_stamps.insert(rel_path.clone(), stamp);
                self.missing_paths.remove(&rel_path);
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                self.remove_file(&rel_path);
                self.disk_stamps.insert(rel_path.clone(), stamp);
                self.missing_paths.insert(rel_path);
                continue;
            };
            self.edge_cache.invalidate(&rel_path);
            self.apply_disk_text(
                plan,
                runner,
                dynamic_grammars,
                &rel_path,
                &text,
                Some(stamp),
            );
        }
    }

    /// Restores a closed buffer from its on-disk bytes, or removes it if gone.
    pub(super) fn reload_from_disk(
        &mut self,
        repo_root: &Path,
        plan: &Plan,
        runner: Option<&DuplicateRunner>,
        dynamic_grammars: &DynamicGrammarRegistry,
        rel_path: &str,
    ) {
        self.indexed_sources.remove(rel_path);
        let full = repo_root.join(rel_path);
        let stamp = read_disk_stamp(&full);
        let Ok(text) = fs::read_to_string(&full) else {
            self.remove_file(rel_path);
            self.missing_paths.insert(rel_path.to_owned());
            return;
        };
        self.apply_disk_text(plan, runner, dynamic_grammars, rel_path, &text, stamp);
    }

    fn apply_disk_text(
        &mut self,
        plan: &Plan,
        runner: Option<&DuplicateRunner>,
        dynamic_grammars: &DynamicGrammarRegistry,
        rel_path: &str,
        text: &str,
        stamp: Option<DiskStamp>,
    ) {
        let outcome = self.update_buffer(
            plan,
            runner,
            dynamic_grammars,
            rel_path,
            text,
            SyntaxErrorPolicy::IncludePeers,
        );
        self.indexed_sources.remove(rel_path);
        if outcome.is_some() {
            self.missing_paths.remove(rel_path);
        } else {
            self.remove_file(rel_path);
            self.missing_paths.insert(rel_path.to_owned());
        }
        if let Some(meta) = stamp {
            self.disk_stamps.insert(rel_path.to_owned(), meta);
        }
    }

    /// Computes structured three-tier clone clusters across all indexed files.
    pub(super) fn detect_clone_clusters(&self, plan: &Plan) -> Vec<CloneCluster> {
        let Ok(dup_cfg) = resolve_duplicate_config(plan) else {
            return Vec::new();
        };
        let file_refs: Vec<(&str, &[DuplicateFragment])> = self
            .fragments
            .iter()
            .map(|(path, frags)| (path.as_str(), frags.as_slice()))
            .collect();
        detect_clone_clusters(&file_refs, &dup_cfg)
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
pub(super) fn spawn_warmup(
    repo_root: PathBuf,
    plan: Plan,
    dynamic_grammars: DynamicGrammarRegistry,
) -> Receiver<WarmupSnapshot> {
    let (tx, rx) = sync_channel(1);
    let _ = Builder::new()
        .name("kiban-lsp-warmup".to_owned())
        .spawn(move || {
            let snapshot = build_warmup_snapshot(&repo_root, &plan, &dynamic_grammars);
            let _ = tx.send(snapshot);
        });
    rx
}

fn build_warmup_snapshot(
    repo_root: &Path,
    plan: &Plan,
    dynamic_grammars: &DynamicGrammarRegistry,
) -> WarmupSnapshot {
    let mut index = WorkspaceIndex::new();
    let mut fragments = BTreeMap::new();
    let mut markdown_paths = Vec::new();
    let mut disk_stamps = BTreeMap::new();
    let mut skipped_paths = Vec::new();
    let runner = DuplicateRunner::from_plan(plan, &[]).ok().flatten();
    let Ok((discovered, _audit)) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &plan.ignore,
        &FileScope::All,
    ) else {
        return WarmupSnapshot {
            index,
            fragments,
            markdown_paths,
            disk_stamps,
            skipped_paths,
        };
    };
    let generated_cfg = GeneratedFilterConfig::default();
    let index_cfg = IndexConfig::from_dynamic_registry(dynamic_grammars);
    let mut parser = Parser::new();

    for file in discovered {
        if Path::new(&file.display_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            markdown_paths.push(file.display_path.clone());
        }
        let stamp = read_disk_stamp(&file.path);
        let Ok(bytes) = fs::read(&file.path) else {
            skipped_paths.push(file.display_path);
            continue;
        };
        if classify_generated(&file.display_path, &bytes, &generated_cfg).is_some() {
            skipped_paths.push(file.display_path);
            continue;
        }
        let Some(lang) = detect_language(&file.display_path, &bytes, dynamic_grammars) else {
            skipped_paths.push(file.display_path);
            continue;
        };
        let Some(grammar) = dynamic_grammars.language_for_id(&lang) else {
            skipped_paths.push(file.display_path);
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            skipped_paths.push(file.display_path);
            continue;
        }
        let Some(tree) = parser.parse(&bytes, None) else {
            skipped_paths.push(file.display_path);
            continue;
        };
        if let Some(meta) = stamp {
            disk_stamps.insert(file.display_path.clone(), meta);
        }
        let entry = extract_file_entry(&file.display_path, lang.clone(), &tree, &bytes, &index_cfg);
        index.upsert_entry(entry);
        if let Some(dup_runner) = runner.as_ref() {
            let syntax = dynamic_grammars.comment_syntax_for(&lang);
            let suppressions = collect_suppressions_with_syntax(
                &file.display_path,
                &tree,
                &bytes,
                &plan.disable_config,
                syntax,
            );
            let frags = match &lang {
                LanguageId::Builtin(builtin) => {
                    dup_runner.extract(&file.display_path, *builtin, &tree, &bytes, &suppressions)
                }
                LanguageId::Dynamic(name) => {
                    dynamic_grammars.get(name).map_or_else(Vec::new, |loaded| {
                        dup_runner.extract_dynamic(
                            &file.display_path,
                            loaded,
                            &tree,
                            &bytes,
                            &suppressions,
                        )
                    })
                }
            };
            if !frags.is_empty() {
                fragments.insert(file.display_path, frags);
            }
        }
    }

    WarmupSnapshot {
        index,
        fragments,
        markdown_paths,
        disk_stamps,
        skipped_paths,
    }
}

fn detect_language(
    rel_path: &str,
    bytes: &[u8],
    dynamic_grammars: &DynamicGrammarRegistry,
) -> Option<LanguageId> {
    let path = Path::new(rel_path);
    Language::from_path(path)
        .map(LanguageId::Builtin)
        .or_else(|| {
            dynamic_grammars
                .detect_path(path)
                .map(LoadedDynamicGrammar::language_id)
        })
        .or_else(|| {
            path.extension()
                .is_none()
                .then(|| Language::from_shebang(bytes).map(LanguageId::Builtin))
                .flatten()
        })
}
