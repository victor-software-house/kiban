//! Auto-discovery of `.kiban/` and `kiban.luau` configuration files.

use std::fs;
use std::path::{Path, PathBuf};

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

/// Discovers repository `.kiban/` files or root `kiban.luau` in sorted order.
///
/// Order:
/// 1. Root `kiban.luau` (when `.kiban/` is absent)
/// 2. `.kiban/init.luau` (first when present)
/// 3. `.kiban/*.luau` (sorted lexically, excluding `init.luau`)
/// 4. `.kiban/components/*.luau` (sorted lexically)
/// 5. `.kiban/checks/*.luau` (sorted lexically)
///
/// `.kiban/lib/` is never auto-executed; modules there are imported via
/// `@lib/...`.
///
/// # Errors
///
/// Returns [`KibanError::Config`] if both `kiban.luau` and `.kiban/` exist or
/// neither exists, or [`KibanError::Io`] if reading a directory or file fails.
pub fn discover_config_sources(repo_root: &Path) -> Result<Vec<ConfigSource>, KibanError> {
    let single = repo_root.join("kiban.luau");
    let dir = repo_root.join(".kiban");

    let has_single = single.is_file();
    let has_dir = dir.is_dir();

    if has_single && has_dir {
        return Err(KibanError::config(
            repo_root,
            "found both kiban.luau and .kiban/; keep only one configuration layout",
        ));
    }

    let mut ordered_paths = Vec::new();
    if has_single {
        ordered_paths.push(single);
    } else if has_dir {
        let init = dir.join("init.luau");
        if init.is_file() {
            ordered_paths.push(init);
        }
        let mut top_level = collect_luau_files(&dir)?;
        top_level.retain(|p| p.file_name().is_none_or(|name| name != "init.luau"));
        ordered_paths.extend(top_level);

        for subdir in ["components", "checks"] {
            let sub_path = dir.join(subdir);
            if sub_path.is_dir() {
                ordered_paths.extend(collect_luau_files(&sub_path)?);
            }
        }
    } else {
        return Err(KibanError::config(
            repo_root,
            "no kiban.luau or .kiban/ directory found",
        ));
    }

    if ordered_paths.is_empty() {
        return Err(KibanError::config(
            &dir,
            ".kiban/ contains no .luau files to load",
        ));
    }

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
