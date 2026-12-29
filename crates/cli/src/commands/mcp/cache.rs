//! Warm repo cache for `kiban mcp`.
//!
//! Stores indexes, module graphs, and clone fragments per repo under
//! per-workspace locks with shared `Arc` snapshots.

mod sync;
#[cfg(test)]
mod tests;

#[cfg(all(unix, feature = "mcp-daemon"))]
use std::collections::BTreeSet;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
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
    pub(super) plan: Option<Plan>,
    pub(super) corpus: Arc<IndexedCorpus>,
    pub(super) fragment_config_hash: Option<[u8; 32]>,
    pub(super) stamps: BTreeMap<String, FileStamp>,
    pub(super) edge_cache: StubEdgeCache,
    pub(super) graph: Option<Arc<ModuleGraph>>,
    pub(super) graph_stale: bool,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) synced_gen: u64,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) watch_coverage: WatchCoverage,
    pub(super) last_accessed: Instant,
}

impl WarmWorkspace {
    fn load_initial(repo_root: &Path) -> Self {
        let index = default_index_file(repo_root)
            .as_deref()
            .map_or_else(WorkspaceIndex::new, WorkspaceIndex::load_cache);
        Self {
            plan: None,
            corpus: Arc::new(IndexedCorpus {
                index,
                fragments: BTreeMap::new(),
            }),
            fragment_config_hash: None,
            stamps: BTreeMap::new(),
            edge_cache: StubEdgeCache::default(),
            graph: None,
            graph_stale: true,
            #[cfg(all(unix, feature = "mcp-daemon"))]
            synced_gen: 0,
            #[cfg(all(unix, feature = "mcp-daemon"))]
            watch_coverage: WatchCoverage::Unwatched,
            last_accessed: Instant::now(),
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn watch_targets(&self, canonical_root: &Path) -> Vec<PathBuf> {
        let mut paths = BTreeSet::new();
        paths.insert(canonical_root.to_path_buf());
        for rel in CONFIG_WATCH_CANDIDATES {
            let candidate = canonical_root.join(rel);
            if candidate.exists() {
                paths.insert(candidate);
            }
        }
        for rel in self.stamps.keys() {
            let full = canonical_root.join(rel);
            paths.insert(full.clone());
            let mut ancestor = full.parent();
            while let Some(dir) = ancestor {
                if dir == canonical_root || !dir.starts_with(canonical_root) {
                    break;
                }
                if !paths.insert(dir.to_path_buf()) {
                    break;
                }
                ancestor = dir.parent();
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
    fn new(repo_root: &Path) -> Self {
        Self {
            dirty_gen: AtomicU64::new(1),
            config_dirty: AtomicBool::new(true),
            state: Mutex::new(WarmWorkspace::load_initial(repo_root)),
        }
    }
}

#[cfg(all(unix, feature = "mcp-daemon"))]
fn is_clean_watched(ws: &WarmWorkspace, current_gen: u64, config_dirty: bool) -> bool {
    ws.watch_coverage == WatchCoverage::Complete && !config_dirty && ws.synced_gen == current_gen
}

#[cfg(not(all(unix, feature = "mcp-daemon")))]
const fn is_clean_watched(_ws: &WarmWorkspace, _current_gen: u64, _config_dirty: bool) -> bool {
    false
}

/// Thread-safe cache of indexes, graphs, and clone fragments per repo.
#[derive(Debug, Default)]
pub(super) struct WorkspaceCacheStore {
    workspaces: Mutex<BTreeMap<PathBuf, Arc<WorkspaceSlot>>>,
}

impl WorkspaceCacheStore {
    fn get_or_insert_slot(&self, canonical: &Path) -> Arc<WorkspaceSlot> {
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            guard
                .entry(canonical.to_path_buf())
                .or_insert_with(|| Arc::new(WorkspaceSlot::new(canonical))),
        )
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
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

        let gen_before = slot.dirty_gen.load(Ordering::Acquire);
        let config_dirty = slot.config_dirty.load(Ordering::Acquire);
        if is_clean_watched(&ws, gen_before, config_dirty)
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

        let need_reload = slot.config_dirty.swap(false, Ordering::AcqRel) || ws.plan.is_none();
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
        let refreshed_files = sync_warm_workspace(&canonical, &plan, &mut ws)?;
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

    pub(super) fn module_graph(&self, repo_root: &Path) -> Arc<ModuleGraph> {
        let canonical = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let slot = self.get_or_insert_slot(&canonical);
        let mut ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !ws.graph_stale
            && let Some(graph) = ws.graph.as_ref()
        {
            return Arc::clone(graph);
        }
        let entries: Vec<_> = ws.corpus.index.entries().cloned().collect();
        let graph = Arc::new(ModuleGraph::build(&canonical, &entries, &mut ws.edge_cache));
        ws.graph = Some(Arc::clone(&graph));
        ws.graph_stale = false;
        graph
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn collect_watch_targets(&self, canonical_root: &Path) -> Option<Vec<PathBuf>> {
        let slot = self.get_slot(canonical_root)?;
        let ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
        Some(ws.watch_targets(canonical_root))
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn needs_watch_registration(&self, canonical_root: &Path) -> bool {
        self.get_slot(canonical_root).is_some_and(|slot| {
            let ws = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
            ws.watch_coverage == WatchCoverage::Unwatched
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
                        let keep = slot
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .last_accessed
                            .elapsed()
                            < idle_ttl;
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
            ws.graph_stale = true;
            ws.fragment_config_hash = None;
            Arc::make_mut(&mut ws.corpus).fragments.clear();
            ws.edge_cache = StubEdgeCache::default();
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
