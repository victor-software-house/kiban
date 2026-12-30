//! Warm cache types and manifest hashing for `kiban mcp`.

#[cfg(all(unix, feature = "mcp-daemon"))]
use std::iter;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use blake3::Hasher;
use kiban_arch::{ModuleGraph, StubEdgeCache};
use kiban_core::{cache::DuplicateFragment, plan::Plan};
use kiban_index::{WorkspaceIndex, default_index_file};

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
pub(in crate::commands::mcp) enum WatchCoverage {
    Unwatched,
    Complete,
    Overflowed,
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands::mcp) enum ConfigChange {
    CodeOnly,
    ConfigOrGit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands::mcp) enum WatchTracking {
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
pub(in crate::commands::mcp) struct IndexedCorpus {
    pub(in crate::commands::mcp) index: WorkspaceIndex,
    pub(in crate::commands::mcp) fragments: BTreeMap<String, Vec<DuplicateFragment>>,
}

/// Repo snapshot used by one MCP tool call.
#[derive(Debug)]
pub(in crate::commands::mcp) struct WorkspaceSnapshot {
    pub(in crate::commands::mcp) plan: Plan,
    pub(in crate::commands::mcp) corpus: Arc<IndexedCorpus>,
    pub(in crate::commands::mcp) refreshed_files: usize,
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
    pub(super) fn new_unloaded() -> Self {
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

    pub(super) fn ensure_disk_cache_loaded(&mut self, repo_root: &Path) {
        if self.loaded_from_disk {
            return;
        }
        self.loaded_from_disk = true;
        if let Some(cache_path) = default_index_file(repo_root) {
            Arc::make_mut(&mut self.corpus).index = WorkspaceIndex::load_cache(&cache_path);
        }
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    pub(super) fn watch_targets(&self, canonical_root: &Path) -> Vec<PathBuf> {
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

pub(super) fn graph_manifest_hash(canonical_root: &Path, index: &WorkspaceIndex) -> [u8; 32] {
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
