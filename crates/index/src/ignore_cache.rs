//! Per-folder ignore frame cache keyed by `(folder_path, content_hash,
//! parent_hash)` with subtree-only invalidation.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use blake3::Hasher;
use serde::{Deserialize, Serialize};

/// Parent chain hash used for the repository root frame.
pub const ROOT_PARENT_HASH: [u8; 32] = [0u8; 32];

/// Cache key identifying one compiled folder ignore frame.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct IgnoreFrameKey {
    /// Normalized repository-relative POSIX folder path (`""` for repo root).
    pub folder_path: String,
    /// `BLAKE3` digest of this folder's ignore source bytes.
    pub content_hash: [u8; 32],
    /// Combined `BLAKE3` chain digest of the parent folder frame.
    pub parent_hash: [u8; 32],
}

impl IgnoreFrameKey {
    /// Builds a normalized cache key for `folder_path`.
    #[must_use]
    pub fn new(folder_path: &str, content_hash: [u8; 32], parent_hash: [u8; 32]) -> Self {
        Self {
            folder_path: normalize_folder_path(folder_path),
            content_hash,
            parent_hash,
        }
    }

    /// Computes the deterministic chain hash combining folder path, content
    /// hash, and parent hash.
    #[must_use]
    pub fn chain_hash(&self) -> [u8; 32] {
        compute_chain_hash(&self.folder_path, &self.content_hash, &self.parent_hash)
    }
}

/// One cached folder ignore frame with its key and derived chain hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedIgnoreFrame<F> {
    /// Key `(folder_path, content_hash, parent_hash)` that produced this frame.
    pub key: IgnoreFrameKey,
    /// Combined `BLAKE3` chain hash propagated to child folder frames.
    pub chain_hash: [u8; 32],
    /// Compiled frame payload stored for reuse.
    pub frame: F,
}

/// In-memory cache of folder ignore frames with O(subtree) invalidation.
///
/// Frames are indexed by normalized repository-relative folder path and
/// validated against `(folder_path, content_hash, parent_hash)` on lookup.
/// Invalidating one folder drops only that folder and its descendants, leaving
/// sibling folders cached.
#[derive(Debug, Clone)]
pub struct IgnoreFrameCache<F> {
    frames: BTreeMap<String, CachedIgnoreFrame<F>>,
}

impl<F> Default for IgnoreFrameCache<F> {
    fn default() -> Self {
        Self::new()
    }
}

impl<F> IgnoreFrameCache<F> {
    /// Creates an empty cache of folder ignore frames.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            frames: BTreeMap::new(),
        }
    }

    /// Returns the number of cached folder frames.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Returns `true` when no folder frames are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Looks up a cached frame matching `key` exactly (folder, content hash,
    /// and parent hash).
    #[must_use]
    pub fn get(&self, key: &IgnoreFrameKey) -> Option<&CachedIgnoreFrame<F>> {
        self.frames
            .get(&key.folder_path)
            .filter(|entry| entry.key == *key)
    }

    /// Looks up whatever frame is cached at `folder_path`, ignoring
    /// hashes.
    #[must_use]
    pub fn get_by_folder(&self, folder_path: &str) -> Option<&CachedIgnoreFrame<F>> {
        let normalized = normalize_folder_path(folder_path);
        self.frames.get(&normalized)
    }

    /// Stores `frame` under `key` and returns its derived `chain_hash`.
    pub fn insert(&mut self, key: IgnoreFrameKey, frame: F) -> [u8; 32] {
        let chain_hash = key.chain_hash();
        let folder = key.folder_path.clone();
        self.frames.insert(
            folder,
            CachedIgnoreFrame {
                key,
                chain_hash,
                frame,
            },
        );
        chain_hash
    }

    /// Drops the cached frame at `folder_path` and every cached descendant
    /// frame while keeping sibling and ancestor frames intact.
    ///
    /// Returns the number of evicted frames.
    pub fn invalidate_subtree(&mut self, folder_path: &str) -> usize {
        let target = normalize_folder_path(folder_path);
        let before = self.frames.len();
        if target.is_empty() {
            self.frames.clear();
            return before;
        }
        self.frames
            .retain(|candidate, _| !is_same_or_descendant(candidate, &target));
        before.saturating_sub(self.frames.len())
    }

    /// Drops every cached folder frame.
    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// Iterates over cached folder paths in deterministic lexicographical
    /// order.
    pub fn folder_paths(&self) -> impl Iterator<Item = &str> {
        self.frames.keys().map(String::as_str)
    }
}

/// Normalizes a repository-relative folder path to POSIX form (`""` for root).
#[must_use]
pub fn normalize_folder_path(raw: &str) -> String {
    let posix = raw.replace('\\', "/");
    let mut trimmed = posix.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed = trimmed.trim_matches('/');
    if trimmed == "." { String::new() } else { trimmed.to_owned() }
}

/// Returns directory depth below the repository root (`0` for `""`).
#[must_use]
pub fn folder_depth(folder_path: &str) -> usize {
    let normalized = normalize_folder_path(folder_path);
    if normalized.is_empty() { 0 } else { normalized.split('/').count() }
}

/// Returns `true` when `candidate` equals `ancestor` or sits strictly inside
/// `ancestor` at a path-segment boundary.
#[must_use]
pub fn is_same_or_descendant(candidate: &str, ancestor: &str) -> bool {
    if ancestor.is_empty() {
        return true;
    }
    candidate == ancestor
        || candidate
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Returns the parent folder of a normalized POSIX folder path (`None` for
/// `""`).
#[must_use]
pub fn parent_folder(folder_path: &str) -> Option<&str> {
    if folder_path.is_empty() {
        return None;
    }
    match folder_path.rsplit_once('/') {
        Some((parent, _)) => Some(parent),
        None => Some(""),
    }
}

/// Computes a deterministic `BLAKE3` chain hash from folder path, content
/// hash, and parent chain hash.
#[must_use]
pub fn compute_chain_hash(
    folder_path: &str,
    content_hash: &[u8; 32],
    parent_hash: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = Hasher::new();
    hasher.update(folder_path.as_bytes());
    hasher.update(b"\0");
    hasher.update(content_hash);
    hasher.update(parent_hash);
    *hasher.finalize().as_bytes()
}
