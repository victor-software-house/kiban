//! Live symbol and subtype maps with a `BLAKE3` disk cache.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use kiban_core::{
    cache::default_cache_file,
    error::KibanError,
    private_io::{read_private, write_private_atomic},
};
use serde::{Deserialize, Serialize};

use crate::{
    IndexConfig,
    artifacts::{ArtifactOverlay, EvidenceSource},
    entry::FileIndexEntry,
    slab::fnv1a_64,
};

const INDEX_SCHEMA_VERSION: u32 = 2;
const MAX_INDEX_CACHE_BYTES: u64 = 128 * 1024 * 1024;

/// Returns the default on-disk path for the persisted [`WorkspaceIndex`].
#[must_use]
pub fn default_index_file(repo_root: &Path) -> Option<PathBuf> {
    default_cache_file(repo_root).map(|path| path.with_extension("index.json"))
}

/// Change flags returned by [`WorkspaceIndex::upsert_entry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpsertDelta {
    /// True when raw file bytes changed compared to the previous entry.
    pub content_changed: bool,
    /// True when declarations, signatures, imports, or supertypes changed.
    pub stub_changed: bool,
    /// True when non-trivia tokens changed.
    pub dup_changed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedIndex {
    schema_version: u32,
    entries: Vec<FileIndexEntry>,
}

/// Live workspace index with file entries and lookup maps.
#[derive(Debug, Default, Clone)]
pub struct WorkspaceIndex {
    next_id: u32,
    entries: BTreeMap<u32, FileIndexEntry>,
    path_to_id: BTreeMap<String, u32>,
    symbol_to_files: BTreeMap<u64, BTreeSet<u32>>,
    subtype_to_files: BTreeMap<u64, BTreeSet<u32>>,
    artifact_overlay: ArtifactOverlay,
}

impl WorkspaceIndex {
    /// Creates an empty workspace index.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of indexed files.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no files are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up an indexed file entry by repository-relative path.
    #[must_use]
    pub fn get_by_path(&self, path: &str) -> Option<&FileIndexEntry> {
        let id = self.path_to_id.get(path)?;
        self.entries.get(id)
    }

    /// Iterates over all indexed entries in deterministic file-ID order.
    pub fn entries(&self) -> impl Iterator<Item = &FileIndexEntry> {
        self.entries.values()
    }

    /// Adds or updates `entry`.
    /// Updates lookup maps only when `stub_hash` changes.
    pub fn upsert_entry(&mut self, entry: FileIndexEntry) -> UpsertDelta {
        if let Some(&existing_id) = self.path_to_id.get(&entry.path)
            && let Some(prev) = self.entries.get(&existing_id)
        {
            let delta = UpsertDelta {
                content_changed: prev.content_hash != entry.content_hash,
                stub_changed: prev.stub_hash != entry.stub_hash,
                dup_changed: prev.dup_hash != entry.dup_hash,
            };
            if delta.stub_changed {
                let prev_clone = prev.clone();
                self.remove_postings(existing_id, &prev_clone);
                self.insert_postings(existing_id, &entry);
            }
            self.entries.insert(existing_id, entry);
            return delta;
        }

        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.path_to_id.insert(entry.path.clone(), id);
        self.insert_postings(id, &entry);
        self.entries.insert(id, entry);
        UpsertDelta {
            content_changed: true,
            stub_changed: true,
            dup_changed: true,
        }
    }

    /// Removes `path` and drops all its symbol and subtype postings right away.
    pub fn remove_file(&mut self, path: &str) -> bool {
        let Some((id, prev)) = self
            .path_to_id
            .remove(path)
            .and_then(|id| self.entries.remove(&id).map(|prev| (id, prev)))
        else {
            return false;
        };
        self.remove_postings(id, &prev);
        true
    }

    /// Returns file paths that declare `symbol_name`.
    #[must_use]
    pub fn files_for_symbol(&self, symbol_name: &str) -> Vec<&str> {
        let hash = fnv1a_64(symbol_name.as_bytes());
        let mut out = BTreeSet::new();
        if let Some(ids) = self.symbol_to_files.get(&hash) {
            out.extend(
                ids.iter()
                    .filter_map(|id| self.entries.get(id))
                    .filter(|entry| entry.symbols.iter().any(|sym| sym.name == symbol_name))
                    .map(|entry| entry.path.as_str()),
            );
        }
        out.extend(self.artifact_overlay.files_for_symbol(symbol_name));
        out.into_iter().collect()
    }

    /// Returns file paths that extend or implement `supertype_name`.
    #[must_use]
    pub fn files_for_subtype(&self, supertype_name: &str) -> Vec<&str> {
        let hash = fnv1a_64(supertype_name.as_bytes());
        let mut out = BTreeSet::new();
        if let Some(ids) = self.subtype_to_files.get(&hash) {
            out.extend(
                ids.iter()
                    .filter_map(|id| self.entries.get(id))
                    .filter(|entry| entry.supertypes.iter().any(|sup| sup == supertype_name))
                    .map(|entry| entry.path.as_str()),
            );
        }
        out.extend(self.artifact_overlay.files_for_subtype(supertype_name));
        out.into_iter().collect()
    }

    /// Merges a verified offline [`ArtifactOverlay`] into this index.
    pub fn merge_artifact_overlay(&mut self, overlay: ArtifactOverlay) {
        self.artifact_overlay.merge_from(overlay);
    }

    /// Returns the merged offline [`ArtifactOverlay`].
    #[must_use]
    pub const fn artifact_overlay(&self) -> &ArtifactOverlay {
        &self.artifact_overlay
    }

    /// Returns the active [`EvidenceSource`] for `path`.
    #[must_use]
    pub fn evidence_source(&self, path: &str) -> EvidenceSource {
        self.artifact_overlay.evidence_source(path)
    }

    /// Filters files in RAM with the six-layer slab.
    #[must_use]
    pub fn candidate_files_for_query(
        &self,
        query: &str,
        max_edits: usize,
        config: &IndexConfig,
    ) -> Vec<&str> {
        let slab_cfg = config.slab_config();
        self.entries
            .values()
            .filter(|entry| {
                entry.slab.may_match_camel(query)
                    || entry.slab.may_match_substring(query, slab_cfg)
                    || (max_edits > 0 && entry.slab.may_match_fuzzy(query, max_edits))
            })
            .map(|entry| entry.path.as_str())
            .collect()
    }

    /// Loads a saved index from disk, or returns an empty one on error.
    #[must_use]
    pub fn load_cache(path: &Path) -> Self {
        let Some(persisted) = read_private(path, MAX_INDEX_CACHE_BYTES)
            .and_then(|bytes| serde_json::from_slice::<PersistedIndex>(&bytes).ok())
            .filter(|persisted| persisted.schema_version == INDEX_SCHEMA_VERSION)
        else {
            return Self::new();
        };
        let mut index = Self::new();
        for entry in persisted.entries {
            let _ = index.upsert_entry(entry);
        }
        index
    }

    /// Saves this index to disk with private file mode.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError`] when encoding or file write fails.
    pub fn save_cache(&self, path: &Path) -> Result<(), KibanError> {
        let persisted = PersistedIndex {
            schema_version: INDEX_SCHEMA_VERSION,
            entries: self.entries.values().cloned().collect(),
        };
        let bytes = serde_json::to_vec(&persisted)
            .map_err(|err| KibanError::serialization("workspace index", err))?;
        write_private_atomic(path, &bytes)
    }

    fn insert_postings(&mut self, id: u32, entry: &FileIndexEntry) {
        for sym in &entry.symbols {
            let hash = fnv1a_64(sym.name.as_bytes());
            self.symbol_to_files.entry(hash).or_default().insert(id);
        }
        for sup in &entry.supertypes {
            let hash = fnv1a_64(sup.as_bytes());
            self.subtype_to_files.entry(hash).or_default().insert(id);
        }
    }

    fn remove_postings(&mut self, id: u32, entry: &FileIndexEntry) {
        for sym in &entry.symbols {
            let hash = fnv1a_64(sym.name.as_bytes());
            if let Some(set) = self.symbol_to_files.get_mut(&hash) {
                set.remove(&id);
                if set.is_empty() {
                    self.symbol_to_files.remove(&hash);
                }
            }
        }
        for sup in &entry.supertypes {
            let hash = fnv1a_64(sup.as_bytes());
            if let Some(set) = self.subtype_to_files.get_mut(&hash) {
                set.remove(&id);
                if set.is_empty() {
                    self.subtype_to_files.remove(&hash);
                }
            }
        }
    }
}
