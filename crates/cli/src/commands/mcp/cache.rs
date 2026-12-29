//! Warm repo cache for `kiban mcp`.
//!
//! Stores indexes, module graphs, and clone fragments per repo.

mod sync;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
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
    ".config/kiban.luau",
    ".kiban/init.luau",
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

/// Snapshot of indexed files and clone fragments shared between warm state
/// and tool calls.
#[derive(Debug, Clone, Default)]
pub(super) struct IndexedCorpus {
    pub(super) index: WorkspaceIndex,
    pub(super) fragments: BTreeMap<String, Vec<DuplicateFragment>>,
}

/// Repo snapshot used by one MCP tool call.
#[derive(Debug)]
pub(super) struct WorkspaceSnapshot {
    pub(super) plan: Plan,
    pub(super) corpus: IndexedCorpus,
    pub(super) refreshed_files: usize,
}

#[derive(Debug)]
pub(super) struct WarmWorkspace {
    pub(super) plan: Option<Plan>,
    pub(super) corpus: IndexedCorpus,
    pub(super) stamps: BTreeMap<String, FileStamp>,
    pub(super) edge_cache: StubEdgeCache,
    pub(super) graph: Option<ModuleGraph>,
    pub(super) graph_stale: bool,
    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) dirty: bool,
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
            corpus: IndexedCorpus {
                index,
                fragments: BTreeMap::new(),
            },
            stamps: BTreeMap::new(),
            edge_cache: StubEdgeCache::default(),
            graph: None,
            graph_stale: true,
            #[cfg(all(unix, feature = "mcp-daemon"))]
            dirty: true,
            #[cfg(all(unix, feature = "mcp-daemon"))]
            watch_coverage: WatchCoverage::Unwatched,
            last_accessed: Instant::now(),
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    fn watch_targets(&self, canonical_root: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::with_capacity(self.stamps.len() + CONFIG_WATCH_CANDIDATES.len());
        for rel in CONFIG_WATCH_CANDIDATES {
            let candidate = canonical_root.join(rel);
            if candidate.exists() {
                paths.push(candidate);
            }
        }
        for rel in self.stamps.keys() {
            paths.push(canonical_root.join(rel));
        }
        paths
    }
}

#[cfg(all(unix, feature = "mcp-daemon"))]
fn is_clean_watched(ws: &WarmWorkspace) -> bool {
    ws.watch_coverage == WatchCoverage::Complete && !ws.dirty
}

#[cfg(not(all(unix, feature = "mcp-daemon")))]
const fn is_clean_watched(_ws: &WarmWorkspace) -> bool {
    false
}

/// Thread-safe cache of indexes, graphs, and clone fragments per repo.
#[derive(Debug, Default)]
pub(super) struct WorkspaceCacheStore {
    workspaces: Mutex<BTreeMap<PathBuf, WarmWorkspace>>,
}

impl WorkspaceCacheStore {
    pub(super) fn refresh_workspace(
        &self,
        repo_root: &Path,
    ) -> Result<(WorkspaceSnapshot, PathBuf)> {
        let canonical = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let mut ws = {
            let mut guard = self
                .workspaces
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard
                .remove(&canonical)
                .unwrap_or_else(|| WarmWorkspace::load_initial(&canonical))
        };

        ws.last_accessed = Instant::now();
        if is_clean_watched(&ws)
            && let Some(plan) = ws.plan.clone()
        {
            let snapshot = WorkspaceSnapshot {
                plan,
                corpus: ws.corpus.clone(),
                refreshed_files: 0,
            };
            self.workspaces
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(canonical.clone(), ws);
            return Ok((snapshot, canonical));
        }

        let plan = match ws.plan.take() {
            Some(existing) if is_clean_watched(&ws) => existing,
            _ => load_plan_or_default(&canonical)?,
        };
        let refreshed_files = sync_warm_workspace(&canonical, &plan, &mut ws)?;
        ws.plan = Some(plan.clone());
        #[cfg(all(unix, feature = "mcp-daemon"))]
        {
            ws.dirty = false;
        }
        let snapshot = WorkspaceSnapshot {
            plan,
            corpus: ws.corpus.clone(),
            refreshed_files,
        };
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(canonical.clone(), ws);
        Ok((snapshot, canonical))
    }

    pub(super) fn module_graph(&self, repo_root: &Path, index: &WorkspaceIndex) -> ModuleGraph {
        let canonical = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(ws) = guard.get_mut(&canonical) {
            if !ws.graph_stale
                && let Some(graph) = ws.graph.as_ref()
            {
                return graph.clone();
            }
            let entries: Vec<_> = index.entries().cloned().collect();
            let graph = ModuleGraph::build(&canonical, &entries, &mut ws.edge_cache);
            ws.graph = Some(graph.clone());
            ws.graph_stale = false;
            return graph;
        }
        drop(guard);
        let entries: Vec<_> = index.entries().cloned().collect();
        let mut edge_cache = StubEdgeCache::default();
        ModuleGraph::build(&canonical, &entries, &mut edge_cache)
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn collect_watch_targets(&self, canonical_root: &Path) -> Option<Vec<PathBuf>> {
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(canonical_root)
            .map(|ws| ws.watch_targets(canonical_root))
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn needs_watch_registration(&self, canonical_root: &Path) -> bool {
        let guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard
            .get(canonical_root)
            .is_some_and(|ws| ws.watch_coverage == WatchCoverage::Unwatched)
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn mark_dirty(&self, canonical_root: &Path, change: ConfigChange) {
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(ws) = guard.get_mut(canonical_root) {
            ws.dirty = true;
            ws.graph_stale = true;
            if change == ConfigChange::ConfigOrGit {
                ws.plan = None;
            }
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn set_watch_coverage(&self, canonical_root: &Path, coverage: WatchCoverage) {
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(ws) = guard.get_mut(canonical_root) {
            ws.watch_coverage = coverage;
        }
    }

    pub(super) fn reclaim(&self, action: PressureAction, idle_ttl: Duration) -> CacheStats {
        let mut guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match action {
            PressureAction::Critical => {
                guard.clear();
            }
            PressureAction::Warn => {
                let now = Instant::now();
                guard.retain(|_, ws| now.saturating_duration_since(ws.last_accessed) < idle_ttl);
                for ws in guard.values_mut() {
                    ws.graph = None;
                    ws.graph_stale = true;
                    ws.corpus.fragments.clear();
                    ws.edge_cache = StubEdgeCache::default();
                    #[cfg(all(unix, feature = "mcp-daemon"))]
                    {
                        ws.dirty = true;
                    }
                }
            }
        }
        summarize_locked(&guard)
    }

    pub(super) fn stats(&self) -> CacheStats {
        let guard = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        summarize_locked(&guard)
    }
}

fn summarize_locked(workspaces: &BTreeMap<PathBuf, WarmWorkspace>) -> CacheStats {
    let cached_graphs = workspaces.values().filter(|ws| ws.graph.is_some()).count();
    let fragment_files = workspaces
        .values()
        .map(|ws| ws.corpus.fragments.len())
        .sum::<usize>();
    CacheStats {
        workspaces: workspaces.len(),
        cached_graphs,
        fragment_files,
    }
}
