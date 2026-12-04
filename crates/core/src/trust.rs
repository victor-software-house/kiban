//! Persisted workspace trust decisions for `kiban lsp`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

use serde::{Deserialize, Serialize};

use crate::error::KibanError;

const TRUST_SCHEMA_VERSION: u32 = 1;

/// Whether a workspace is trusted to run repo-local `proc` or `fs` callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustLevel {
    /// Only pure declarative rules and built-in checks may run.
    Untrusted,
    /// Repo-local `.kiban/checks/*.luau` callbacks may run in `kiban lsp`.
    Trusted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrustDisk {
    version: u32,
    trusted_roots: BTreeSet<String>,
}

/// Stored list of trusted repo roots in the state directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustStore {
    trusted_roots: BTreeSet<String>,
}

impl TrustStore {
    /// Creates an empty trust store.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            trusted_roots: BTreeSet::new(),
        }
    }

    /// Loads trust state from `state_file`.
    ///
    /// Missing or unreadable files return an empty store so untrusted repos
    /// stay safe by default.
    #[must_use]
    pub fn load(state_file: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(state_file) else {
            return Self::new();
        };
        let Ok(disk) = serde_json::from_str::<TrustDisk>(&raw) else {
            return Self::new();
        };
        if disk.version != TRUST_SCHEMA_VERSION {
            return Self::new();
        }
        Self {
            trusted_roots: disk.trusted_roots,
        }
    }

    /// Loads trust state from the default path in user state when set.
    #[must_use]
    pub fn load_default() -> Self {
        default_trust_file().map_or_else(Self::new, |path| Self::load(&path))
    }

    /// Returns [`TrustLevel::Trusted`] if `repo_root` is recorded as trusted.
    #[must_use]
    pub fn level_for(&self, repo_root: &Path) -> TrustLevel {
        let key = canonical_key(repo_root);
        if self.trusted_roots.contains(&key) {
            TrustLevel::Trusted
        } else {
            TrustLevel::Untrusted
        }
    }

    /// Returns true if `repo_root` is recorded as trusted.
    #[must_use]
    pub fn is_trusted(&self, repo_root: &Path) -> bool {
        self.level_for(repo_root) == TrustLevel::Trusted
    }

    /// Marks `repo_root` as trusted and returns its canonical path string.
    pub fn trust(&mut self, repo_root: &Path) -> String {
        let key = canonical_key(repo_root);
        self.trusted_roots.insert(key.clone());
        key
    }

    /// Removes `repo_root` from the trust list.
    ///
    /// Returns true if the entry existed before removal.
    pub fn revoke(&mut self, repo_root: &Path) -> bool {
        let key = canonical_key(repo_root);
        self.trusted_roots.remove(&key)
    }

    /// Returns all trusted repository root paths in sorted order.
    #[must_use]
    pub fn roots(&self) -> Vec<String> {
        self.trusted_roots.iter().cloned().collect()
    }

    /// Writes trust state atomically to `state_file`.
    ///
    /// # Errors
    ///
    /// Returns [`KibanError::Io`] or [`KibanError::Eval`] if writing or
    /// renaming fails.
    pub fn save(&self, state_file: &Path) -> Result<(), KibanError> {
        if let Some(parent) = state_file.parent() {
            fs::create_dir_all(parent).map_err(|err| KibanError::io(parent, err))?;
        }
        let disk = TrustDisk {
            version: TRUST_SCHEMA_VERSION,
            trusted_roots: self.trusted_roots.clone(),
        };
        let encoded = serde_json::to_vec_pretty(&disk)
            .map_err(|err| KibanError::Eval(format!("failed to encode trust store: {err}")))?;
        let tmp_name = format!(
            "{}.tmp.{}",
            state_file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("trust.json"),
            process::id()
        );
        let tmp_path = state_file.with_file_name(tmp_name);
        fs::write(&tmp_path, encoded).map_err(|err| KibanError::io(&tmp_path, err))?;
        fs::rename(&tmp_path, state_file).map_err(|err| {
            let _ = fs::remove_file(&tmp_path);
            KibanError::io(state_file, err)
        })
    }
}

/// Returns `${XDG_STATE_HOME:-$HOME/.local/state}/kiban/trust.json`.
#[must_use]
pub fn default_trust_file() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("state"))
        })?;
    Some(base.join("kiban").join("trust.json"))
}

fn canonical_key(repo_root: &Path) -> String {
    repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}
