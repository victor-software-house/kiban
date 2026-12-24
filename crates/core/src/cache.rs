//! File cache keyed by path, hash, and config digest.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fmt::Debug;
use std::path::{Path, PathBuf};

use blake3::Hash;
use serde::{Deserialize, Serialize};

use crate::VERSION;
use crate::diagnostic::{Diagnostic, Span};
use crate::error::KibanError;
use crate::private_io::{self, ParentDirPolicy};

const CACHE_SCHEMA_VERSION: u32 = 4;
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAC_KEY_CONTEXT: &str = "kiban remote eval cache snapshot v1";
const MAC_PREFIX: &[u8] = b"kiban-mac-v1:";

/// Source that populated the evaluation cache for a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheSource {
    /// No local or remote cache matched.
    #[default]
    Cold,
    /// Loaded from the local disk cache.
    Local,
    /// Hydrated from the remote BLAKE3 cache.
    Remote,
}

/// Controls whether remote cache uploads run after checking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RemoteCacheWrite {
    /// Read from remote cache only (safe default for untrusted branches).
    #[default]
    ReadOnly,
    /// Upload updated snapshots back to the remote cache.
    ReadWrite,
}

/// Settings for an optional remote BLAKE3 evaluation cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCacheConfig {
    /// Base cache endpoint (`https://...`, `http://...`, or `file:///...`).
    pub endpoint: String,
    /// Optional bearer token for HTTP endpoints.
    pub token: Option<String>,
    /// Required shared secret authenticating remote snapshots with a BLAKE3
    /// keyed MAC. Unsigned, tampered, or unkeyed snapshots are always rejected.
    pub signing_key: String,
    /// Read-only vs read-write policy.
    pub write: RemoteCacheWrite,
    /// Per-request timeout in milliseconds (default `3000`).
    pub timeout_ms: u64,
}

impl RemoteCacheConfig {
    /// Default remote cache request timeout in milliseconds.
    pub const DEFAULT_TIMEOUT_MS: u64 = 3_000;

    /// Creates a read-only remote cache config with the default timeout.
    #[must_use]
    pub fn read_only(endpoint: impl Into<String>, signing_key: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            token: None,
            signing_key: signing_key.into(),
            write: RemoteCacheWrite::ReadOnly,
            timeout_ms: Self::DEFAULT_TIMEOUT_MS,
        }
    }
}

/// Content-addressed remote cache backend for [`EvalCache`] snapshots.
pub trait RemoteCache: Debug + Send + Sync {
    /// Returns true when a remote snapshot already exists for `key`.
    fn exists(&self, key: &str) -> bool;

    /// Fetches raw cache bytes for `key`, returning `None` on miss or error.
    fn get(&self, key: &str) -> Option<Vec<u8>>;

    /// Stores raw cache bytes for `key` (best-effort, non-fatal on failure).
    fn put(&self, key: &str, bytes: &[u8]);
}

/// Controls whether incremental caching is used during `kiban check`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// Read and update the cache file on disk.
    #[default]
    Enabled,
    /// Ignore any cached entries and write nothing to disk.
    Disabled,
}

/// Cached line counts and moved test targets for one Rust source file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStructureSummary {
    /// Total lines in the file.
    pub total_lines: usize,
    /// Lines inside inline `#[cfg(test)]` modules.
    pub inline_test_lines: usize,
    /// Repo-relative candidate paths declared by `#[cfg(test)] mod name;`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved_test_targets: Vec<String>,
    /// Repo-relative candidate paths declared by non-test `mod name;`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prod_mod_targets: Vec<String>,
}

/// Borrowed view of one cached file entry returned by
/// [`EvalCache::lookup_full`].
#[derive(Debug, Clone, Copy)]
pub struct CachedFileView<'a> {
    /// Cached per-file diagnostics.
    pub diagnostics: &'a [Diagnostic],
    /// Optional Rust structure summary.
    pub structure: Option<&'a FileStructureSummary>,
    /// Optional extracted duplicate fragments (`None` if skipped in a partial
    /// run).
    pub duplicates: Option<&'a [DuplicateFragment]>,
}

const fn default_fragment_tier() -> u8 {
    1
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires &T"
)]
const fn is_tier_one(tier: &u8) -> bool {
    *tier == 1
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires &T"
)]
const fn is_false(flag: &bool) -> bool {
    !*flag
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires &T"
)]
const fn is_zero_u64(val: &u64) -> bool {
    *val == 0
}

/// Cached structural clone fragment extracted from one source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateFragment {
    /// Canonical language key (for example `"rust"` or `"typescript"`).
    pub language: String,
    /// 128-bit BLAKE3 hex digest of the normalized syntax token stream.
    pub digest: String,
    /// Source span of the fragment in the file.
    pub span: Span,
    /// Normalized non-trivia token count.
    pub tokens: usize,
    /// Inclusive source line count.
    pub lines: usize,
    /// Detection tier (`1` exact or renamed, `2` gapped, `3` near-miss).
    #[serde(default = "default_fragment_tier", skip_serializing_if = "is_tier_one")]
    pub tier: u8,
    /// Optional enclosing function, method, or type name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// True when the fragment sits inside a public or exported item.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_exported: bool,
    /// Depth-2 AST-shape hash for structural baseline matching.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub ast_shape: u64,
    /// Optional normalized subtree multiset hashes for Tier-3 near-miss checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtree_hashes: Vec<u64>,
    /// Optional per-statement digests for Tier-2 gapped sibling chaining.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stmt_hashes: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFile {
    blake3: String,
    diagnostics: Vec<Diagnostic>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    structure: Option<FileStructureSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duplicates: Option<Vec<DuplicateFragment>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheDisk {
    version: u32,
    kiban_version: String,
    config_digest: String,
    entries: BTreeMap<String, CachedFile>,
}

/// Per-repository incremental cache keyed by `(path, blake3, config_digest)`.
#[derive(Debug, Clone)]
pub struct EvalCache {
    config_digest: String,
    entries: BTreeMap<String, CachedFile>,
}

impl EvalCache {
    /// Creates an empty cache bound to `config_digest`.
    #[must_use]
    pub fn new(config_digest: impl Into<String>) -> Self {
        Self {
            config_digest: config_digest.into(),
            entries: BTreeMap::new(),
        }
    }

    /// Loads a cache file when schema, crate version, and config digest match.
    ///
    /// Corrupt, missing, or stale cache files return an empty cache.
    #[must_use]
    pub fn load(cache_file: &Path, config_digest: &str) -> Self {
        let Some(raw) = private_io::read_private(cache_file, MAX_CACHE_BYTES) else {
            return Self::new(config_digest);
        };
        Self::decode_bytes(&raw, config_digest).unwrap_or_else(|| Self::new(config_digest))
    }

    /// Decodes a serialized cache snapshot when schema, crate version, and
    /// `config_digest` match.
    #[must_use]
    pub fn decode_bytes(bytes: &[u8], config_digest: &str) -> Option<Self> {
        let disk = serde_json::from_slice::<CacheDisk>(bytes).ok()?;
        if disk.version != CACHE_SCHEMA_VERSION
            || disk.kiban_version != VERSION
            || disk.config_digest != config_digest
        {
            return None;
        }
        Some(Self {
            config_digest: disk.config_digest,
            entries: disk.entries,
        })
    }

    /// Encodes this cache snapshot as compact JSON bytes.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Eval`] if serialization fails.
    pub fn encode_bytes(&self) -> Result<Vec<u8>, KibanError> {
        let disk = CacheDisk {
            version: CACHE_SCHEMA_VERSION,
            kiban_version: VERSION.to_owned(),
            config_digest: self.config_digest.clone(),
            entries: self.entries.clone(),
        };
        serde_json::to_vec(&disk)
            .map_err(|err| KibanError::Eval(format!("failed to encode cache: {err}")))
    }

    /// Encodes this cache snapshot authenticated with a BLAKE3 keyed MAC.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Eval`] if `signing_key` is empty or
    /// serialization fails.
    pub fn encode_authenticated(&self, signing_key: &str) -> Result<Vec<u8>, KibanError> {
        if signing_key.trim().is_empty() {
            return Err(KibanError::Eval(
                "remote cache signing key must not be empty".to_owned(),
            ));
        }
        let payload = self.encode_bytes()?;
        let key = blake3::derive_key(MAC_KEY_CONTEXT, signing_key.as_bytes());
        let mac = blake3::keyed_hash(&key, &payload).to_hex();
        let mut out = Vec::with_capacity(MAC_PREFIX.len() + mac.len() + 1 + payload.len());
        out.extend_from_slice(MAC_PREFIX);
        out.extend_from_slice(mac.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(&payload);
        Ok(out)
    }

    /// Decodes a remote cache snapshot after verifying its BLAKE3 keyed MAC in
    /// constant time. Unsigned, unkeyed, or tampered snapshots return `None`.
    #[must_use]
    pub fn decode_authenticated(
        bytes: &[u8],
        config_digest: &str,
        signing_key: &str,
    ) -> Option<Self> {
        if signing_key.trim().is_empty() {
            return None;
        }
        let rest = bytes.strip_prefix(MAC_PREFIX)?;
        let newline = rest.iter().position(|&byte| byte == b'\n')?;
        let mac_hex = rest.get(..newline)?;
        let payload = rest.get(newline + 1..)?;
        let claimed = Hash::from_hex(mac_hex).ok()?;
        let key = blake3::derive_key(MAC_KEY_CONTEXT, signing_key.as_bytes());
        let expected = blake3::keyed_hash(&key, payload);
        (claimed == expected)
            .then(|| Self::decode_bytes(payload, config_digest))
            .flatten()
    }

    /// Returns true when the cache contains no file entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the content-addressed remote snapshot key for this cache.
    #[must_use]
    pub fn remote_key(&self) -> String {
        format!(
            "v{CACHE_SCHEMA_VERSION}/{VERSION}/{}.json",
            self.config_digest
        )
    }

    /// Returns cached diagnostics when `path` matches `blake3`.
    #[must_use]
    pub fn lookup(&self, path: &str, blake3: &str) -> Option<&[Diagnostic]> {
        self.lookup_entry(path, blake3).map(|(diags, _)| diags)
    }

    /// Returns cached diagnostics and structure summary when `blake3` matches.
    #[must_use]
    pub fn lookup_entry(
        &self,
        path: &str,
        blake3: &str,
    ) -> Option<(&[Diagnostic], Option<&FileStructureSummary>)> {
        let entry = self.entries.get(path)?;
        (entry.blake3 == blake3).then_some((entry.diagnostics.as_slice(), entry.structure.as_ref()))
    }

    /// Returns cached diagnostics, structure summary, and clone fragments when
    /// `blake3` matches.
    #[must_use]
    pub fn lookup_full(&self, path: &str, blake3: &str) -> Option<CachedFileView<'_>> {
        let entry = self.entries.get(path)?;
        (entry.blake3 == blake3).then_some(CachedFileView {
            diagnostics: entry.diagnostics.as_slice(),
            structure: entry.structure.as_ref(),
            duplicates: entry.duplicates.as_deref(),
        })
    }

    /// Inserts or replaces one file's cached diagnostics.
    pub fn record(&mut self, path: String, blake3: String, diagnostics: Vec<Diagnostic>) {
        self.record_full(path, blake3, diagnostics, None, None);
    }

    /// Inserts or replaces one file's cached diagnostics and structure metrics.
    pub fn record_with_structure(
        &mut self,
        path: String,
        blake3: String,
        diagnostics: Vec<Diagnostic>,
        structure: Option<FileStructureSummary>,
    ) {
        self.record_full(path, blake3, diagnostics, structure, None);
    }

    /// Inserts or replaces one file's diagnostics, structure metrics, and
    /// duplicate fragments.
    pub fn record_full(
        &mut self,
        path: String,
        blake3: String,
        diagnostics: Vec<Diagnostic>,
        structure: Option<FileStructureSummary>,
        duplicates: Option<Vec<DuplicateFragment>>,
    ) {
        self.entries.insert(
            path,
            CachedFile {
                blake3,
                diagnostics,
                structure,
                duplicates,
            },
        );
    }

    /// Retains only entries present in `live_paths`, returning how many stale
    /// entries were dropped.
    pub fn retain_paths(&mut self, live_paths: &BTreeSet<String>) -> usize {
        let before = self.entries.len();
        self.entries.retain(|path, _| live_paths.contains(path));
        before.saturating_sub(self.entries.len())
    }

    /// Writes the cache atomically to `cache_file` with `0700`/`0600`
    /// permissions and an exclusive `flock`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Io`] or [`KibanError::Eval`] if creating the
    /// parent dir, locking, serializing, or renaming fails.
    pub fn save(&self, cache_file: &Path) -> Result<(), KibanError> {
        self.save_with_policy(cache_file, ParentDirPolicy::EnforcePrivate)
    }

    /// Writes the cache atomically to `cache_file` with `0600` file
    /// permissions, an exclusive `flock`, and the given parent-directory
    /// policy.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Io`] or [`KibanError::Eval`] if creating the
    /// parent dir, locking, serializing, or renaming fails.
    pub fn save_with_policy(
        &self,
        cache_file: &Path,
        policy: ParentDirPolicy,
    ) -> Result<(), KibanError> {
        let encoded = self.encode_bytes()?;
        private_io::write_private_atomic_with_policy(cache_file, &encoded, policy)
    }
}

/// Returns `${XDG_CACHE_HOME:-$HOME/.cache}` when set in the environment.
#[must_use]
pub fn xdg_cache_dir() -> Option<PathBuf> {
    env::var_os("XDG_CACHE_HOME")
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}

/// Returns the default path under `$XDG_CACHE_HOME/kiban/eval/`.
#[must_use]
pub fn default_cache_file(repo_root: &Path) -> Option<PathBuf> {
    let base = xdg_cache_dir()?;
    let canonical = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    let key = blake3::hash(canonical.to_string_lossy().as_bytes())
        .to_hex()
        .to_string();
    Some(base.join("kiban").join("eval").join(format!("{key}.json")))
}
