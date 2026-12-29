//! `.luaurc` reader and `@alias` path lookup.

#[cfg(test)]
pub(crate) mod tests;

use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use kiban_core::error::KibanError;
use serde::Deserialize;

/// Settings read from `.luaurc`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LuauRc {
    /// Luau mode (`strict`, `nonstrict`, or `nocheck`).
    pub language_mode: Option<String>,
    /// Lowercase alias map from `.luaurc`, rooted at the repo.
    pub aliases: BTreeMap<String, PathBuf>,
    /// BLAKE3 digest of `.luaurc` when the file exists on disk.
    pub digest: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLuauRc {
    #[serde(default)]
    language_mode: Option<String>,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
}

impl LuauRc {
    /// Reads `<repo_root>/.luaurc` if it exists, or returns defaults.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Io`] on a read error, or
    /// [`KibanError::Config`] on bad JSON or paths.
    pub fn load(repo_root: &Path) -> Result<Self, KibanError> {
        let rc_path = repo_root.join(".luaurc");
        if !rc_path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&rc_path).map_err(|err| KibanError::io(&rc_path, err))?;
        let digest = blake3::hash(raw.as_bytes()).to_hex().to_string();
        let parsed: RawLuauRc = serde_json::from_str(&raw)
            .map_err(|err| KibanError::config(&rc_path, format!("invalid JSON: {err}")))?;

        let mut aliases = BTreeMap::new();
        for (alias, target) in parsed.aliases {
            let target_path = Path::new(&target);
            match (
                is_valid_alias_name(&alias),
                has_parent_dir(target_path) || target_path.is_absolute(),
            ) {
                (false, _) => {
                    return Err(KibanError::config(
                        &rc_path,
                        format!("invalid alias name {alias:?}"),
                    ));
                }
                (true, true) => {
                    return Err(KibanError::config(
                        &rc_path,
                        format!("alias {alias:?} must stay inside the repository: {target:?}"),
                    ));
                }
                (true, false) => {}
            }
            let joined = normalize_inside(repo_root, &repo_root.join(target_path));
            aliases.insert(alias.to_ascii_lowercase(), joined);
        }

        Ok(Self {
            language_mode: parsed.language_mode,
            aliases,
            digest: Some(digest),
        })
    }

    /// Resolves a Luau `require(...)` path from `.luaurc` aliases or the caller
    /// dir.
    ///
    /// Blocks `..` climbs, root paths, and files outside `repo_root`.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::UnsafeRequire`] on blocked paths, unknown
    /// aliases, or missing files.
    pub fn resolve_require(
        &self,
        repo_root: &Path,
        caller_file: &Path,
        specifier: &str,
    ) -> Result<PathBuf, KibanError> {
        validate_require_specifier(specifier)?;
        let base = self.resolve_require_base(repo_root, caller_file, specifier)?;
        let resolved = find_luau_module(&base).ok_or_else(|| KibanError::UnsafeRequire {
            specifier: specifier.to_owned(),
            reason: format!("no .luau module found at {}", base.display()),
        })?;

        let canonical_root = repo_root
            .canonicalize()
            .map_err(|err| KibanError::io(repo_root, err))?;
        let canonical_target = resolved
            .canonicalize()
            .map_err(|err| KibanError::io(&resolved, err))?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err(KibanError::UnsafeRequire {
                specifier: specifier.to_owned(),
                reason: "resolved module escapes repository root".to_owned(),
            });
        }

        Ok(canonical_target)
    }

    fn resolve_require_base(
        &self,
        repo_root: &Path,
        caller_file: &Path,
        specifier: &str,
    ) -> Result<PathBuf, KibanError> {
        if let Some(rest) = specifier.strip_prefix('@') {
            let (alias_raw, sub) = rest.split_once('/').unwrap_or((rest, ""));
            let key = alias_raw.to_ascii_lowercase();
            let root = self
                .aliases
                .get(&key)
                .ok_or_else(|| KibanError::UnsafeRequire {
                    specifier: specifier.to_owned(),
                    reason: format!("unknown alias '@{alias_raw}'; define it in .luaurc"),
                })?;
            Ok(if sub.is_empty() { root.clone() } else { root.join(sub) })
        } else if let Some(rest) = specifier.strip_prefix("./") {
            let caller_dir = caller_file.parent().unwrap_or(repo_root);
            Ok(caller_dir.join(rest))
        } else {
            Err(KibanError::UnsafeRequire {
                specifier: specifier.to_owned(),
                reason: "require(...) must start with '@alias/' or './'".to_owned(),
            })
        }
    }
}

fn validate_require_specifier(specifier: &str) -> Result<(), KibanError> {
    let reason = match specifier {
        "" => Some("module specifier must not be empty"),
        s if s.contains("..") => {
            Some("parent-directory traversal ('..') is forbidden; declare an @alias in .luaurc")
        }
        s if s.starts_with(['/', '\\']) => Some("absolute paths are forbidden in require(...)"),
        _ => None,
    };
    reason.map_or(Ok(()), |reason| {
        Err(KibanError::UnsafeRequire {
            specifier: specifier.to_owned(),
            reason: reason.to_owned(),
        })
    })
}

fn is_valid_alias_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn normalize_inside(root: &Path, candidate: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if out != root {
                    let _ = out.pop();
                }
            }
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn find_luau_module(base: &Path) -> Option<PathBuf> {
    (base.extension().is_some_and(|ext| ext == "luau") && base.is_file())
        .then(|| base.to_path_buf())
        .or_else(|| {
            let with_ext = base.with_extension("luau");
            with_ext.is_file().then_some(with_ext)
        })
        .or_else(|| {
            let init = base.join("init.luau");
            init.is_file().then_some(init)
        })
}
