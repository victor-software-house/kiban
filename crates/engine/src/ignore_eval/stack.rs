//! Per-folder `IgnoreStack` backed by `kiban-index::IgnoreFrameCache`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use globset::{Glob, GlobMatcher, GlobSet};
use ignore::WalkBuilder;
use kiban_core::{
    diagnostic::{Diagnostic, Span, sort_diagnostics},
    error::KibanError,
    plan::IgnoreConfig,
};
use kiban_index::{
    IgnoreFrameCache, IgnoreFrameKey, folder_depth, is_same_or_descendant, normalize_folder_path,
    parent_folder,
};

use super::{
    audit::{
        CompiledNestedFrame, CompiledRootEntry, collect_audit_diagnostics,
        collect_frame_missing_reason_diags, compile_nested_frame, compute_root_hash,
        folder_for_file, folder_in_audit_scope, normalize_rel_path,
    },
    parser::parse_nested_ignore_file,
};
use crate::{
    files::compile_glob_set,
    task_queue::{SuppressionOrigin, SuppressionSite},
};

const ABSENT_FRAME_HASH: [u8; 32] = [0xff; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderLoadMode {
    RefreshFromDisk,
    CachedFirst,
}

/// Controls which folders emit unused-rule and missing-reason audit findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreAuditScope<'a> {
    /// Full scan: report unused rules and missing reasons across root entries
    /// and loaded nested ignore files.
    Full,
    /// Scoped scan (like `--changed`): skip unused rules and check only folders
    /// touched by `active_paths`.
    Scoped(&'a [String]),
}

pub(super) struct CompiledRootPattern {
    pub(super) negated: bool,
    pub(super) matcher: GlobMatcher,
}

/// Deepest-wins ignore stack shared by `kiban check`, `kiban fix`,
/// `kiban map`, and `kiban lsp`.
///
/// Root rules from `.kiban/init.luau` and `repo.generated` form the base
/// frame. Folder frames cache in [`IgnoreFrameCache`] by
/// `(folder_path, content_hash, parent_hash)` so edits drop only one subtree.
pub struct IgnoreStack {
    config: IgnoreConfig,
    root_generated: GlobSet,
    root_entries: Vec<CompiledRootEntry>,
    has_root_negation: bool,
    root_chain_hash: [u8; 32],
    cache: IgnoreFrameCache<Option<CompiledNestedFrame>>,
    live_overrides: BTreeMap<String, Option<String>>,
    folders_with_negations: BTreeSet<String>,
    frames_compiled: usize,
}

impl fmt::Debug for IgnoreStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IgnoreStack")
            .field("nested_enabled", &self.config.nested_enabled)
            .field("nested_filename", &self.config.nested_filename)
            .field("max_nested_depth", &self.config.max_nested_depth)
            .field("cached_frames", &self.cache.len())
            .field("frames_compiled", &self.frames_compiled)
            .finish_non_exhaustive()
    }
}

impl IgnoreStack {
    /// Builds an empty [`IgnoreStack`] with no root patterns and default
    /// nested ignore settings.
    #[must_use]
    pub fn empty() -> Self {
        let config = IgnoreConfig::default();
        let root_chain_hash = compute_root_hash(&config, &[]);
        Self {
            config,
            root_generated: GlobSet::empty(),
            root_entries: Vec::new(),
            has_root_negation: false,
            root_chain_hash,
            cache: IgnoreFrameCache::new(),
            live_overrides: BTreeMap::new(),
            folders_with_negations: BTreeSet::new(),
            frames_compiled: 0,
        }
    }

    /// Builds an [`IgnoreStack`] rooted at `config` and `generated_globs`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::InvalidPattern`] or [`KibanError::Eval`] when a
    /// root ignore or generated glob is invalid.
    pub fn new(config: IgnoreConfig, generated_globs: &[String]) -> Result<Self, KibanError> {
        let root_generated = compile_glob_set(generated_globs)?;
        let mut root_entries = Vec::with_capacity(config.entries.len());
        let mut has_root_negation = false;
        for entry in &config.entries {
            let mut patterns = Vec::with_capacity(entry.paths.len());
            for raw in &entry.paths {
                let (negated, body) = raw
                    .strip_prefix('!')
                    .map_or((false, raw.as_str()), |rest| (true, rest));
                if negated {
                    has_root_negation = true;
                }
                let matcher = Glob::new(body)
                    .map_err(|err| KibanError::invalid_pattern("ignore glob", raw, err))?
                    .compile_matcher();
                patterns.push(CompiledRootPattern { negated, matcher });
            }
            root_entries.push(CompiledRootEntry {
                entry: entry.clone(),
                patterns,
                hits: AtomicUsize::new(0),
            });
        }

        let root_chain_hash = compute_root_hash(&config, generated_globs);
        Ok(Self {
            config,
            root_generated,
            root_entries,
            has_root_negation,
            root_chain_hash,
            cache: IgnoreFrameCache::new(),
            live_overrides: BTreeMap::new(),
            folders_with_negations: BTreeSet::new(),
            frames_compiled: 0,
        })
    }

    /// Returns the active [`IgnoreConfig`].
    #[must_use]
    pub const fn config(&self) -> &IgnoreConfig {
        &self.config
    }

    /// Returns how many nested ignore frames were parsed and compiled since
    /// this stack was created (excluding cache hits).
    #[must_use]
    pub const fn frames_compiled(&self) -> usize {
        self.frames_compiled
    }

    /// Returns the number of cached folder entries in the underlying
    /// [`IgnoreFrameCache`].
    #[must_use]
    pub fn cached_frame_count(&self) -> usize {
        self.cache.len()
    }

    /// Returns `true` when `rel_path` names a nested ignore file governed by
    /// this stack (respecting `nested_enabled`, `nested_filename`, and
    /// `max_nested_depth`).
    #[must_use]
    pub fn is_nested_ignore_path(&self, rel_path: &str) -> bool {
        let normalized = normalize_rel_path(rel_path);
        let matches_name = Path::new(&normalized)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name == self.config.nested_filename);
        self.config.nested_enabled
            && matches_name
            && self.depth_allowed(&folder_for_file(&normalized))
    }

    /// Sets or clears an in-memory buffer for the ignore file in `folder_path`.
    /// Drops cached frames for that folder and its child folders.
    pub fn set_live_override(&mut self, folder_path: &str, content: Option<String>) -> usize {
        let folder = normalize_folder_path(folder_path);
        match content {
            Some(text) => {
                self.live_overrides.insert(folder.clone(), Some(text));
            }
            None => {
                self.live_overrides.remove(&folder);
            }
        }
        self.invalidate_subtree(&folder)
    }

    /// Drops cached frames for `folder_path` and every descendant folder,
    /// leaving sibling and ancestor frames cached.
    pub fn invalidate_subtree(&mut self, folder_path: &str) -> usize {
        let target = normalize_folder_path(folder_path);
        self.folders_with_negations
            .retain(|candidate| !is_same_or_descendant(candidate, &target));
        self.cache.invalidate_subtree(&target)
    }

    /// Resets all atomic rule hit counters to zero before a fresh scan.
    pub fn reset_hit_counts(&self) {
        for entry in &self.root_entries {
            entry.hits.store(0, Ordering::Relaxed);
        }
        for folder in self.cache.folder_paths() {
            if let Some(Some(frame)) = self.cache.get_by_folder(folder).map(|c| &c.frame) {
                for rule in &frame.rules {
                    rule.hits.store(0, Ordering::Relaxed);
                }
            }
        }
    }

    /// Walks `repo_root` up to `max_nested_depth` to load all nested ignore
    /// files in parent-before-child order.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when reading a nested ignore file or compiling a
    /// glob pattern fails.
    pub fn discover_nested_files(&mut self, repo_root: &Path) -> Result<(), KibanError> {
        if !self.config.nested_enabled {
            return Ok(());
        }
        let mut folders = BTreeSet::new();
        let mut builder = WalkBuilder::new(repo_root);
        builder
            .hidden(false)
            .git_ignore(true)
            .filter_entry(|entry| {
                let name = entry.file_name().to_str();
                !matches!(name, Some(".git" | ".pm" | "target" | "node_modules"))
            });
        if let Some(limit) = self.config.max_nested_depth {
            builder.max_depth(Some(limit.saturating_add(1)));
        }

        for entry in builder.build().flatten() {
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            if entry.file_name().to_str() != Some(self.config.nested_filename.as_str()) {
                continue;
            }
            if let Ok(rel) = entry.path().strip_prefix(repo_root) {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let folder = folder_for_file(&rel_str);
                if self.depth_allowed(&folder) {
                    folders.insert(folder);
                }
            }
        }

        self.load_nested_folders(repo_root, folders)
    }

    /// Loads ancestor chains for `folders` in parent-before-child order.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when reading a nested ignore file or compiling a
    /// glob pattern fails.
    pub fn load_nested_folders<I>(&mut self, repo_root: &Path, folders: I) -> Result<(), KibanError>
    where
        I: IntoIterator<Item = String>,
    {
        if !self.config.nested_enabled {
            return Ok(());
        }
        let mut unique: Vec<String> = folders
            .into_iter()
            .map(|f| normalize_folder_path(&f))
            .filter(|f| self.depth_allowed(f))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        unique.sort_by(|a, b| folder_depth(a).cmp(&folder_depth(b)).then_with(|| a.cmp(b)));
        for folder in unique {
            self.ensure_folder_chain_with_mode(repo_root, &folder, FolderLoadMode::CachedFirst)?;
        }
        Ok(())
    }

    /// Ensures every ancestor frame from root down to `folder_path` is cached
    /// and up to date, reusing unchanged frames from [`IgnoreFrameCache`].
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when reading a nested ignore file or compiling a
    /// glob pattern fails.
    pub fn ensure_folder_chain(
        &mut self,
        repo_root: &Path,
        folder_path: &str,
    ) -> Result<(), KibanError> {
        self.ensure_folder_chain_with_mode(repo_root, folder_path, FolderLoadMode::RefreshFromDisk)
    }

    fn ensure_folder_chain_with_mode(
        &mut self,
        repo_root: &Path,
        folder_path: &str,
        mode: FolderLoadMode,
    ) -> Result<(), KibanError> {
        if !self.config.nested_enabled {
            return Ok(());
        }
        let normalized = normalize_folder_path(folder_path);
        let chain = ancestor_folders(&normalized);
        let mut parent_hash = self.root_chain_hash;

        for folder in chain {
            if !self.depth_allowed(&folder) {
                break;
            }
            if mode == FolderLoadMode::CachedFirst
                && let Some(cached) = self.cache.get_by_folder(&folder)
                && cached.key.parent_hash == parent_hash
            {
                parent_hash = cached.chain_hash;
                if cached
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.has_negation)
                {
                    self.folders_with_negations.insert(folder);
                }
                continue;
            }
            let raw_bytes = self.read_nested_file_bytes(repo_root, &folder)?;
            let content_hash = raw_bytes
                .as_deref()
                .map_or(ABSENT_FRAME_HASH, |bytes| *blake3::hash(bytes).as_bytes());
            let key = IgnoreFrameKey::new(&folder, content_hash, parent_hash);

            if let Some(cached) = self.cache.get(&key) {
                parent_hash = cached.chain_hash;
                if cached
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.has_negation)
                {
                    self.folders_with_negations.insert(folder);
                }
                continue;
            }

            let compiled = match raw_bytes {
                Some(bytes) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let file_path = nested_file_rel_path(&folder, &self.config.nested_filename);
                    let parsed = parse_nested_ignore_file(
                        &file_path,
                        &text,
                        &self.config.nested_metadata_keys,
                    );
                    let frame = compile_nested_frame(parsed)?;
                    self.frames_compiled += 1;
                    if frame.has_negation {
                        self.folders_with_negations.insert(folder);
                    }
                    Some(frame)
                }
                None => None,
            };
            parent_hash = self.cache.insert(key, compiled);
        }
        Ok(())
    }

    /// Lazily loads only the ancestor chain needed for `rel_path` and returns
    /// whether `rel_path` is ignored under deepest-wins rules.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when loading or compiling a nested ignore file
    /// in `rel_path`'s ancestor chain fails.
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

    /// Checks whether `rel_path` is ignored, reusing cached folder frames with
    /// zero disk reads until a subtree is dropped.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when loading an uncached ignore file fails.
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

    /// Evaluates `rel_path` against already-loaded frames, updating atomic hit
    /// counters for matched rules.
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

    /// Returns `true` when `dir_rel` is ignored by parent or root rules and no
    /// negation rule within `max_nested_depth` can re-include files inside it.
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

    /// Marks the probe-matching rules that pruned `dir_rel` as used so pruned
    /// folders do not trigger false `kiban/unused-ignore` findings.
    pub(super) fn record_pruned_dir(&self, dir_rel: &str) {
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

    /// Returns diagnostics for a single nested ignore file (parse tag errors
    /// and missing-reason checks), used by `kiban lsp` when editing that file.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when loading or compiling the folder chain fails.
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

    /// Collects unused-rule, missing-reason, and bad-tag audit diagnostics
    /// across root and loaded nested ignore frames for `scope`.
    #[must_use]
    pub fn audit_diagnostics(&self, scope: IgnoreAuditScope<'_>) -> Vec<Diagnostic> {
        collect_audit_diagnostics(&self.config, &self.root_entries, &self.cache, scope)
    }

    /// Collects root and loaded nested ignore rules as [`SuppressionSite`]
    /// entries for task-queue validation within `scope`.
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

    /// Collects [`SuppressionSite`] entries for a single nested ignore file,
    /// used by `kiban lsp` when auditing live `.kibanignore` edits.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError`] when loading or compiling the folder chain fails.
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

    fn read_nested_file_bytes(
        &self,
        repo_root: &Path,
        folder: &str,
    ) -> Result<Option<Vec<u8>>, KibanError> {
        self.live_overrides.get(folder).map_or_else(
            || {
                let rel = nested_file_rel_path(folder, &self.config.nested_filename);
                let full = repo_root.join(&rel);
                if full.is_file() {
                    fs::read(&full)
                        .map(Some)
                        .map_err(|err| KibanError::io(&full, err))
                } else {
                    Ok(None)
                }
            },
            |override_val| Ok(override_val.as_ref().map(|s| s.as_bytes().to_vec())),
        )
    }

    fn depth_allowed(&self, folder: &str) -> bool {
        self.config
            .max_nested_depth
            .is_none_or(|limit| folder_depth(folder) <= limit)
    }
}

fn ancestor_folders(folder_path: &str) -> Vec<String> {
    let mut rev = Vec::new();
    let mut cur: Option<&str> = Some(folder_path);
    while let Some(dir) = cur {
        rev.push(dir.to_owned());
        cur = parent_folder(dir);
    }
    rev.reverse();
    rev
}

fn nested_file_rel_path(folder: &str, filename: &str) -> String {
    if folder.is_empty() {
        filename.to_owned()
    } else {
        format!("{folder}/{filename}")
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
