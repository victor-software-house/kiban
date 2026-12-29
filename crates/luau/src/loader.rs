//! Auto-discovery of `.config/kiban.luau`, `.config/kiban/`, `kiban.luau`, and
//! `.kiban/` configuration files.

use std::{
    fs,
    path::{Path, PathBuf},
};

use kiban_core::error::KibanError;

/// One discovered Luau source file ready for Phase 1 evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigSource {
    /// Repository-relative POSIX path for diagnostics and sorted loading.
    pub display_path: String,
    /// Filesystem path to read.
    pub path: PathBuf,
    /// UTF-8 Luau source contents.
    pub source: String,
    /// BLAKE3 digest of `source`.
    pub digest: String,
}

/// Returns `true` when `repo_root` contains any supported `kiban` config entry:
/// `.config/kiban.luau`, `.config/kiban/`, `kiban.luau`, or `.kiban/`.
#[must_use]
pub fn has_config(repo_root: &Path) -> bool {
    let config_dir = repo_root.join(".config");
    config_dir.join("kiban.luau").is_file()
        || config_dir.join("kiban").is_dir()
        || repo_root.join("kiban.luau").is_file()
        || repo_root.join(".kiban").is_dir()
}

/// Discovers repository `kiban` Luau files in sorted order.
///
/// Supported layouts (keep exactly one):
/// - `.config/kiban.luau`
/// - `.config/kiban/` (`init.luau`, `*.luau`, `components/*.luau`,
///   `checks/*.luau`)
/// - `kiban.luau`
/// - `.kiban/` (`init.luau`, `*.luau`, `components/*.luau`, `checks/*.luau`)
///
/// `.kiban/lib/` and `.config/kiban/lib/` are never auto-executed; modules
/// there are imported via `@lib/...`. Non-Luau state files such as
/// `.kiban/baseline.toml` may coexist with a single-file config.
///
/// # Errors
///
/// Returns [`KibanError::Config`] if multiple layouts contain `.luau` config
/// files or none exist, or [`KibanError::Io`] on read errors.
pub fn discover_config_sources(repo_root: &Path) -> Result<Vec<ConfigSource>, KibanError> {
    let config_root = repo_root.join(".config");
    let single_candidates = [
        (".config/kiban.luau", config_root.join("kiban.luau")),
        ("kiban.luau", repo_root.join("kiban.luau")),
    ];
    let dir_candidates = [
        (".config/kiban/", config_root.join("kiban")),
        (".kiban/", repo_root.join(".kiban")),
    ];

    let mut active_layouts: Vec<(&'static str, Vec<PathBuf>)> = Vec::new();
    for (label, path) in single_candidates {
        if path.is_file() {
            active_layouts.push((label, vec![path]));
        }
    }

    let mut empty_dir: Option<(&'static str, PathBuf)> = None;
    for (label, dir) in dir_candidates {
        if dir.is_dir() {
            let paths = collect_dir_luau_sources(&dir)?;
            if paths.is_empty() {
                if empty_dir.is_none() {
                    empty_dir = Some((label, dir));
                }
            } else {
                active_layouts.push((label, paths));
            }
        }
    }

    let ordered_paths = match active_layouts.len() {
        2.. => {
            let names: Vec<&str> = active_layouts.iter().map(|(label, _)| *label).collect();
            return Err(KibanError::config(
                repo_root,
                format!(
                    "found multiple configuration layouts ({}); keep only one",
                    names.join(", ")
                ),
            ));
        }
        _ => active_layouts
            .pop()
            .map(|(_, paths)| paths)
            .ok_or_else(|| match empty_dir {
                Some((label, dir)) => {
                    KibanError::config(&dir, format!("{label} contains no .luau files to load"))
                }
                None => KibanError::config(
                    repo_root,
                    "no kiban.luau, .kiban/, .config/kiban.luau, or .config/kiban/ configuration found",
                ),
            })?,
    };

    let mut sources = Vec::with_capacity(ordered_paths.len());
    for path in ordered_paths {
        let source = fs::read_to_string(&path).map_err(|err| KibanError::io(&path, err))?;
        let digest = blake3::hash(source.as_bytes()).to_hex().to_string();
        let display_path = path
            .strip_prefix(repo_root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        sources.push(ConfigSource {
            display_path,
            path,
            source,
            digest,
        });
    }
    Ok(sources)
}

fn collect_dir_luau_sources(dir: &Path) -> Result<Vec<PathBuf>, KibanError> {
    let mut ordered = Vec::new();
    let init = dir.join("init.luau");
    if init.is_file() {
        ordered.push(init);
    }
    let mut top_level = collect_luau_files(dir)?;
    top_level.retain(|p| p.file_name().is_none_or(|name| name != "init.luau"));
    ordered.extend(top_level);

    for subdir in ["components", "checks"] {
        let sub_path = dir.join(subdir);
        if sub_path.is_dir() {
            ordered.extend(collect_luau_files(&sub_path)?);
        }
    }
    Ok(ordered)
}

fn collect_luau_files(dir: &Path) -> Result<Vec<PathBuf>, KibanError> {
    let mut files = Vec::new();
    let entries = fs::read_dir(dir).map_err(|err| KibanError::io(dir, err))?;
    for entry_result in entries {
        let entry = entry_result.map_err(|err| KibanError::io(dir, err))?;
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|ext| ext == "luau") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}
