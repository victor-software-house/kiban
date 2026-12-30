//! Warm repo cache for `kiban mcp`.
//!
//! Stores indexes, module graphs, and clone fragments per repo under
//! per-workspace locks with shared `Arc` snapshots.

mod sync;
#[cfg(test)]
mod tests;

#[cfg(all(unix, feature = "mcp-daemon"))]
use std::iter;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use blake3::Hasher;
use kiban_arch::{ModuleGraph, StubEdgeCache};
use kiban_core::{cache::DuplicateFragment, plan::Plan};
use kiban_index::{WorkspaceIndex, default_index_file};

use self::sync::sync_warm_workspace;
use crate::commands::index_cache::load_plan_or_default;

#[cfg(all(unix, feature = "mcp-daemon"))]
const CONFIG_WATCH_CANDIDATES: &[&str] = &[
    "kiban.luau",
    ".config",
    ".config/kiban.luau",
    ".config/kiban",
    ".config/kiban/init.luau",
    ".kiban",
    ".kiban/init.luau",
    ".git",
    ".git/HEAD",
    ".git/index",
];

#[cfg(all(unix, feature = "mcp-daemon"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchCoverage {
    Unwatched,
    Complete,
    Overflowed,
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfigChange {
    CodeOnly,
    ConfigOrGit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchTracking {
    Disabled,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    Enabled,
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[derive(Debug, PartialEq, Eq)]
pub(in crate::commands::mcp) enum WatchTargets {
    Paths(Vec<PathBuf>),
    Truncated,
}

/// Cache trim level on OS memory pressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressureAction {
    /// Drop cached graphs, clone fragments, and idle repos.
    Warn,
    /// Clear all cached repos to free memory.
    Critical,
}

/// Counts for cached MCP workspaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Cached repo count.
    pub workspaces: usize,
    /// Cached `ModuleGraph` count.
    pub cached_graphs: usize,
    /// Files with cached clone fragments.
    pub fragment_files: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DiskFileMeta {
    pub(super) mtime_nanos: u128,
    pub(super) len: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileStamp {
    pub(super) disk: DiskFileMeta,
    pub(super) hash: [u8; 32],
}

/// Indexed files and clone fragments shared via `Arc` between cache and tools.
#[derive(Debug, Clone, Default)]
pub(super) struct IndexedCorpus {
    pub(super) index: WorkspaceIndex,
    pub(super) fragments: BTreeMap<String, Vec<DuplicateFragment>>,
}

/// Repo snapshot used by one MCP tool call.
#[derive(Debug)]
pub(super) struct WorkspaceSnapshot {
    pub(super) plan: Plan,
    pub(super) corpus: Arc<IndexedCorpus>,
    pub(super) refreshed_files: usize,
}

#[derive(Debug)]
pub(super) struct WarmWorkspace {
    pub(super) loaded_from_disk: bool,
    pub(super) plan: Option<Plan>,
    pub(super) corpus: Arc<IndexedCorpus>,
    pub(super) fragment_config_hash: Option<[u8; 32]>,
    pub(super) stamps: BTreeMap<String, FileStamp>,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) watched_dirs: BTreeSet<PathBuf>,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) watch_dirs_truncated: bool,
    pub(super) edge_cache: StubEdgeCache,
    pub(super) graph: Option<Arc<ModuleGraph>>,
    pub(super) graph_manifest_hash: Option<[u8; 32]>,
    pub(super) graph_validated_gen: Option<u64>,
    pub(super) graph_stale: bool,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) synced_gen: u64,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) watch_coverage: WatchCoverage,
    pub(super) last_accessed: Instant,
}

impl WarmWorkspace {
    fn new_unloaded() -> Self {
        Self {
            loaded_from_disk: false,
            plan: None,
            corpus: Arc::new(IndexedCorpus::default()),
            fragment_config_hash: None,
            stamps: BTreeMap::new(),
            #[cfg(all(unix, feature = "mcp-daemon"))]
            watched_dirs: BTreeSet::new(),
            #[cfg(all(unix, feature = "mcp-daemon"))]
            watch_dirs_truncated: false,
            edge_cache: StubEdgeCache::default(),
            graph: None,
            graph_manifest_hash: None,
            graph_validated_gen: None,
            graph_stale: true,
            #[cfg(all(unix, feature = "mcp-daemon"))]
            synced_gen: 0,
            #[cfg(all(unix, feature = "mcp-daemon"))]
            watch_coverage: WatchCoverage::Unwatched,
            last_accessed: Instant::now(),
        }
    }

    pub(super) fn clear_fragments(&mut self) {
        if let Some(corpus) = Arc::get_mut(&mut self.corpus) {
            corpus.fragments.clear();
        } else if !self.corpus.fragments.is_empty() {
            let index = self.corpus.index.clone();
            self.corpus = Arc::new(IndexedCorpus {
                index,
                fragments: BTreeMap::new(),
            });
        }
    }

    fn ensure_disk_cache_loaded(&mut self, repo_root: &Path) {
        if self.loaded_from_disk {
            return;
        }
        self.loaded_from_disk = true;
        if let Some(cache_path) = default_index_file(repo_root) {
            Arc::make_mut(&mut self.corpus).index = WorkspaceIndex::load_cache(&cache_path);
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn watch_targets(&self, canonical_root: &Path) -> Vec<PathBuf> {
        let mut paths = BTreeSet::new();
        paths.insert(canonical_root.to_path_buf());
        let nested_name = self
            .plan
            .as_ref()
            .map_or(".kibanignore", |plan| plan.ignore.nested_filename.as_str());
        for dir in iter::once(canonical_root).chain(self.watched_dirs.iter().map(PathBuf::as_path))
        {
            if dir.exists() {
                paths.insert(dir.to_path_buf());
                for name in [".gitignore", ".ignore", "Cargo.toml", "go.mod", nested_name] {
                    let candidate = dir.join(name);
                    if candidate.is_file() {
                        paths.insert(candidate);
                    }
                }
            }
        }
        for rel in CONFIG_WATCH_CANDIDATES {
            let candidate = canonical_root.join(rel);
            if candidate.exists() {
                paths.insert(candidate);
            }
        }
        for config_dir in [".kiban", ".config/kiban"] {
            if let Ok(entries) = fs::read_dir(canonical_root.join(config_dir)) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        paths.insert(path);
                    }
                }
            }
        }
        for rel in self.stamps.keys() {
            let full = canonical_root.join(rel);
            if full.exists() {
                paths.insert(full);
            }
        }
        paths.into_iter().collect()
    }
}

#[derive(Debug)]
struct WorkspaceSlot {
    dirty_gen: AtomicU64,
    config_dirty: AtomicBool,
    state: Mutex<WarmWorkspace>,
}

impl WorkspaceSlot {
    fn new_unloaded() -> Self {
        Self {
            dirty_gen: AtomicU64::new(1),
            config_dirty: AtomicBool::new(true),
            state: Mutex::new(WarmWorkspace::new_unloaded()),
        }
    }
}

#[cfg(all(unix, feature = "mcp-daemon"))]
fn is_fully_watched(ws: &WarmWorkspace) -> bool {
    ws.watch_coverage == WatchCoverage::Complete
}

#[cfg(not(all(unix, feature = "mcp-daemon")))]
const fn is_fully_watched(_ws: &WarmWorkspace) -> bool {
    false
}

#[cfg(all(unix, feature = "mcp-daemon"))]
fn is_clean_watched(ws: &WarmWorkspace, slot: &WorkspaceSlot, current_gen: u64) -> bool {
    is_fully_watched(ws)
        && !slot.config_dirty.load(Ordering::Acquire)
        && ws.synced_gen == current_gen
}

#[cfg(not(all(unix, feature = "mcp-daemon")))]
const fn is_clean_watched(_ws: &WarmWorkspace, _slot: &WorkspaceSlot, _current_gen: u64) -> bool {
    false
}

/// Thread-safe cache of indexes, graphs, and clone fragments per repo.
#[derive(Debug, Default)]
pub(super) struct WorkspaceCacheStore {
    workspaces: Mutex<BTreeMap<PathBuf, Arc<WorkspaceSlot>>>,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    watch_enabled: AtomicBool,
}

#[cfg(all(unix, feature = "mcp-daemon"))]
fn watch_tracking_for(store: &WorkspaceCacheStore) -> WatchTracking {
    if store.watch_enabled.load(Ordering::Acquire) {
        WatchTracking::Enabled
    } else {
        WatchTracking::Disabled
    }
}

#[cfg(not(all(unix, feature = "mcp-daemon")))]
const fn watch_tracking_for(_store: &WorkspaceCacheStore) -> WatchTracking {
    WatchTracking::Disabled
}

impl WorkspaceCacheStore {
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn set_watch_tracking(&self, tracking: WatchTracking) {
        self.watch_enabled
            .store(tracking == WatchTracking::Enabled, Ordering::Release);
    }
    fn get_or_insert_slot(&self, canonical: &Path) -> Arc<WorkspaceSlot> {
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            guard
                .entry(canonical.to_path_buf())
                .or_insert_with(|| Arc::new(WorkspaceSlot::new_unloaded())),
        )
    }

    fn get_slot(&self, canonical: &Path) -> Option<Arc<WorkspaceSlot>> {
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(canonical)
            .cloned()
    }

    pub(super) fn refresh_workspace(
        &self,
        repo_root: &Path,
    ) -> Result<(WorkspaceSnapshot, PathBuf)> {
        let canonical = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let slot = self.get_or_insert_slot(&canonical);
        let mut ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
        ws.last_accessed = Instant::now();
        ws.ensure_disk_cache_loaded(&canonical);

        let gen_before = slot.dirty_gen.load(Ordering::Acquire);
        if is_clean_watched(&ws, &slot, gen_before)
            && let Some(plan) = ws.plan.clone()
        {
            return Ok((
                WorkspaceSnapshot {
                    plan,
                    corpus: Arc::clone(&ws.corpus),
                    refreshed_files: 0,
                },
                canonical,
            ));
        }

        let fully_watched = is_fully_watched(&ws);
        let need_reload =
            slot.config_dirty.swap(false, Ordering::AcqRel) || !fully_watched || ws.plan.is_none();
        let plan = if need_reload {
            match load_plan_or_default(&canonical) {
                Ok(loaded) => loaded,
                Err(err) => {
                    slot.config_dirty.store(true, Ordering::Release);
                    return Err(err);
                }
            }
        } else {
            ws.plan.clone().unwrap_or_default()
        };
        let tracking = watch_tracking_for(self);
        let refreshed_files = match sync_warm_workspace(&canonical, &plan, &mut ws, tracking) {
            Ok(count) => count,
            Err(err) => {
                slot.config_dirty.store(true, Ordering::Release);
                return Err(err);
            }
        };
        ws.plan = Some(plan.clone());
        #[cfg(all(unix, feature = "mcp-daemon"))]
        if slot.dirty_gen.load(Ordering::Acquire) == gen_before {
            ws.synced_gen = gen_before;
        }
        Ok((
            WorkspaceSnapshot {
                plan,
                corpus: Arc::clone(&ws.corpus),
                refreshed_files,
            },
            canonical,
        ))
    }

    pub(super) fn module_graph(
        &self,
        repo_root: &Path,
        corpus: &Arc<IndexedCorpus>,
    ) -> Arc<ModuleGraph> {
        let canonical = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        if let Some(slot) = self.get_slot(&canonical) {
            let mut ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            if Arc::ptr_eq(&ws.corpus, corpus) {
                let current_gen = slot.dirty_gen.load(Ordering::Acquire);
                let mut manifest_hash = None;
                let fast_reuse = !ws.graph_stale
                    && ws.graph.is_some()
                    && is_clean_watched(&ws, &slot, current_gen)
                    && ws.graph_validated_gen == Some(current_gen);
                if fast_reuse && let Some(graph) = ws.graph.as_ref() {
                    return Arc::clone(graph);
                }
                if !ws.graph_stale && ws.graph.is_some() {
                    let hash = graph_manifest_hash(&canonical, &corpus.index);
                    manifest_hash = Some(hash);
                    if ws.graph_manifest_hash == Some(hash) {
                        ws.graph_validated_gen = Some(current_gen);
                        if let Some(graph) = ws.graph.as_ref() {
                            return Arc::clone(graph);
                        }
                    }
                }
                let hash =
                    manifest_hash.unwrap_or_else(|| graph_manifest_hash(&canonical, &corpus.index));
                if ws.graph_manifest_hash != Some(hash) {
                    ws.edge_cache = StubEdgeCache::default();
                }
                let entries: Vec<_> = corpus.index.entries().cloned().collect();
                let graph = Arc::new(ModuleGraph::build(&canonical, &entries, &mut ws.edge_cache));
                ws.graph = Some(Arc::clone(&graph));
                ws.graph_manifest_hash = Some(hash);
                ws.graph_validated_gen = Some(current_gen);
                ws.graph_stale = false;
                drop(ws);
                return graph;
            }
        }
        let entries: Vec<_> = corpus.index.entries().cloned().collect();
        let mut edge_cache = StubEdgeCache::default();
        Arc::new(ModuleGraph::build(&canonical, &entries, &mut edge_cache))
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn collect_watch_targets(&self, canonical_root: &Path) -> Option<WatchTargets> {
        let slot = self.get_slot(canonical_root)?;
        let ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
        if ws.watch_dirs_truncated {
            return Some(WatchTargets::Truncated);
        }
        Some(WatchTargets::Paths(ws.watch_targets(canonical_root)))
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn needs_watch_registration(&self, canonical_root: &Path) -> bool {
        self.get_slot(canonical_root).is_some_and(|slot| {
            let ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            ws.watch_coverage == WatchCoverage::Unwatched || ws.watch_dirs_truncated
        })
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn mark_dirty(&self, canonical_root: &Path, change: ConfigChange) {
        if let Some(slot) = self.get_slot(canonical_root) {
            if change == ConfigChange::ConfigOrGit {
                slot.config_dirty.store(true, Ordering::Release);
            }
            let _ = slot.dirty_gen.fetch_add(1, Ordering::AcqRel);
            if let Ok(mut ws) = slot.state.try_lock() {
                ws.graph_stale = true;
            }
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn set_watch_coverage(&self, canonical_root: &Path, coverage: WatchCoverage) {
        if let Some(slot) = self.get_slot(canonical_root) {
            let mut ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            ws.watch_coverage = coverage;
        }
    }

    pub(super) fn reclaim(
        &self,
        action: PressureAction,
        idle_ttl: Duration,
    ) -> (CacheStats, Vec<PathBuf>) {
        let mut evicted = Vec::new();
        let remaining: Vec<Arc<WorkspaceSlot>> = {
            let mut guard = self
                .workspaces
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match action {
                PressureAction::Critical => {
                    evicted.extend(guard.keys().cloned());
                    guard.clear();
                    Vec::new()
                }
                PressureAction::Warn => {
                    guard.retain(|root, slot| {
                        let keep = match slot.state.try_lock() {
                            Ok(ws) => ws.last_accessed.elapsed() < idle_ttl,
                            Err(TryLockError::Poisoned(err)) => {
                                err.into_inner().last_accessed.elapsed() < idle_ttl
                            }
                            Err(TryLockError::WouldBlock) => true,
                        };
                        if !keep {
                            evicted.push(root.clone());
                        }
                        keep
                    });
                    guard.values().cloned().collect()
                }
            }
        };

        for slot in &remaining {
            let mut ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            ws.graph = None;
            ws.graph_manifest_hash = None;
            ws.graph_validated_gen = None;
            ws.graph_stale = true;
            ws.fragment_config_hash = None;
            ws.clear_fragments();
            ws.edge_cache = StubEdgeCache::default();
            drop(ws);
            let _ = slot.dirty_gen.fetch_add(1, Ordering::AcqRel);
        }

        (self.stats(), evicted)
    }

    pub(super) fn stats(&self) -> CacheStats {
        let slots: Vec<Arc<WorkspaceSlot>> = {
            let guard = self
                .workspaces
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.values().cloned().collect()
        };
        let mut cached_graphs = 0usize;
        let mut fragment_files = 0usize;
        for slot in &slots {
            let ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            if ws.graph.is_some() {
                cached_graphs += 1;
            }
            fragment_files += ws.corpus.fragments.len();
        }
        CacheStats {
            workspaces: slots.len(),
            cached_graphs,
            fragment_files,
        }
    }
}

fn graph_manifest_hash(canonical_root: &Path, index: &WorkspaceIndex) -> [u8; 32] {
    let mut dirs = BTreeSet::<PathBuf>::new();
    dirs.insert(PathBuf::new());
    for entry in index.entries() {
        let mut cur = Path::new(&entry.path).parent();
        while let Some(rel_dir) = cur {
            dirs.insert(rel_dir.to_path_buf());
            cur = rel_dir.parent();
        }
    }
    let mut hasher = Hasher::new();
    for rel_dir in &dirs {
        for name in ["Cargo.toml", "go.mod"] {
            let full = canonical_root.join(rel_dir).join(name);
            if let Ok(bytes) = fs::read(&full) {
                hasher.update(rel_dir.to_string_lossy().as_bytes());
                hasher.update(b"/");
                hasher.update(name.as_bytes());
                hasher.update(&[0]);
                let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                hasher.update(&len.to_le_bytes());
                hasher.update(&bytes);
                hasher.update(&[0]);
            }
        }
    }
    *hasher.finalize().as_bytes()
}
