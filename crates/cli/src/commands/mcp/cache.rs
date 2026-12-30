//! Warm repo cache for `kiban mcp`.
//!
//! Stores indexes, module graphs, and clone fragments per repo under
//! per-workspace locks with shared `Arc` snapshots.

mod state;
mod sync;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use kiban_arch::{ModuleGraph, StubEdgeCache};

pub use self::state::{CacheStats, PressureAction};
#[cfg(all(unix, feature = "mcp-daemon"))]
pub(super) use self::state::{ConfigChange, WatchCoverage, WatchTargets};
pub(super) use self::state::{IndexedCorpus, WatchTracking, WorkspaceSnapshot};
use self::{
    state::{WarmWorkspace, graph_manifest_hash},
    sync::sync_warm_workspace,
};
use crate::commands::index_cache::load_plan_or_default;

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
