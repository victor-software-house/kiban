//! File discovery with [`IgnoreStack`] look-ahead pruning and audits.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use ignore::WalkBuilder;
use kiban_core::{diagnostic::Diagnostic, error::KibanError, plan::IgnoreConfig};

use super::{
    audit::folder_for_file,
    stack::{IgnoreAuditScope, IgnoreStack},
};
use crate::{
    files::{DiscoveredFile, FileScope, discover_files},
    task_queue::SuppressionSite,
};

/// Result of discovering files with [`IgnoreStack`] including collected
/// root and nested ignore suppression sites.
#[derive(Debug)]
pub struct DiscoveredWithSuppressions {
    /// Kept repository files not excluded by root or nested ignores.
    pub files: Vec<DiscoveredFile>,
    /// Ignore audit diagnostics (unused, missing reason, invalid tag).
    pub diagnostics: Vec<Diagnostic>,
    /// Root and nested ignore suppression sites within the active audit scope.
    pub suppression_sites: Vec<SuppressionSite>,
}

/// Finds repo files and filters them with [`IgnoreStack`].
///
/// # Errors
///
/// Fails with [`KibanError`] on bad globs, file read errors, or Git errors.
pub fn discover_and_filter_files(
    repo_root: &Path,
    generated_globs: &[String],
    config: &IgnoreConfig,
    scope: &FileScope,
) -> Result<(Vec<DiscoveredFile>, Vec<Diagnostic>), KibanError> {
    let discovered = discover_and_filter_with_suppressions(
        repo_root,
        generated_globs,
        config,
        scope,
        ".kiban/init.luau",
    )?;
    Ok((discovered.files, discovered.diagnostics))
}

/// Finds repo files, filters them with [`IgnoreStack`], and returns root and
/// nested ignore [`SuppressionSite`] items for task-queue auditing.
///
/// # Errors
///
/// Fails with [`KibanError`] on bad globs, file read errors, or Git errors.
pub fn discover_and_filter_with_suppressions(
    repo_root: &Path,
    generated_globs: &[String],
    config: &IgnoreConfig,
    scope: &FileScope,
    root_config_path: &str,
) -> Result<DiscoveredWithSuppressions, KibanError> {
    let mut stack = IgnoreStack::new(config.clone(), generated_globs)?;
    let (raw_files, shared_stack) = if repo_root.join(".git").exists() {
        let files = discover_files(repo_root, generated_globs, scope)?;
        let folders: Vec<String> = match scope {
            FileScope::All => files
                .iter()
                .filter(|f| stack.is_nested_ignore_path(&f.display_path))
                .map(|f| folder_for_file(&f.display_path))
                .collect(),
            FileScope::Changed { base_branch: _ } => files
                .iter()
                .map(|f| folder_for_file(&f.display_path))
                .collect(),
        };
        stack.load_nested_folders(repo_root, folders)?;
        (files, Arc::new(stack))
    } else {
        stack.discover_nested_files(repo_root)?;
        let shared = Arc::new(stack);
        let files = walk_non_git_with_lookahead(repo_root, &shared);
        (files, shared)
    };

    let all_rel_paths: Vec<String> = raw_files.iter().map(|f| f.display_path.clone()).collect();
    let mut kept = Vec::with_capacity(raw_files.len());
    for file in raw_files {
        if shared_stack.is_nested_ignore_path(&file.display_path) {
            continue;
        }
        if !shared_stack.evaluate_path_loaded(&file.display_path) {
            kept.push(file);
        }
    }

    let audit_scope = match scope {
        FileScope::All => IgnoreAuditScope::Full,
        FileScope::Changed { base_branch: _ } => IgnoreAuditScope::Scoped(&all_rel_paths),
    };
    let diagnostics = shared_stack.audit_diagnostics(audit_scope);
    let suppression_sites = shared_stack.suppression_sites(audit_scope, root_config_path);
    Ok(DiscoveredWithSuppressions {
        files: kept,
        diagnostics,
        suppression_sites,
    })
}

/// Result of scanning watchable directories in a repository.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WatchDirScan {
    /// Directories to watch for new files or subdirectories.
    pub dirs: BTreeSet<PathBuf>,
    /// `true` when `max_dirs` was reached or a directory could not be read,
    /// meaning watch coverage is incomplete.
    pub truncated: bool,
}

/// Discovers watchable directories using the same ignore rules as
/// [`discover_and_filter_files`], bounded by `max_dirs`.
///
/// # Errors
///
/// Fails with [`KibanError`] on invalid ignore or generated globs.
pub fn discover_watch_dirs(
    repo_root: &Path,
    generated_globs: &[String],
    config: &IgnoreConfig,
    max_dirs: usize,
) -> Result<WatchDirScan, KibanError> {
    let mut stack = IgnoreStack::new(config.clone(), generated_globs)?;
    let is_git = repo_root.join(".git").exists();
    if !is_git {
        stack.discover_nested_files(repo_root)?;
    }
    let shared_stack = Arc::new(stack);
    let root_buf = repo_root.to_path_buf();
    let filter_stack = Arc::clone(&shared_stack);
    let walker = WalkBuilder::new(repo_root)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(is_git)
        .git_global(is_git)
        .filter_entry(move |entry| {
            let name = entry.file_name().to_str();
            let skipped = name == Some(".git")
                || (!is_git && matches!(name, Some(".pm" | "target" | "node_modules")));
            entry.depth() == 0
                || (entry.file_type().is_some_and(|ft| ft.is_dir())
                    && !skipped
                    && entry.path().strip_prefix(&root_buf).is_ok_and(|rel| {
                        let rel_str = rel.to_string_lossy().replace('\\', "/");
                        !filter_stack.is_dir_prunable(&rel_str)
                    }))
        })
        .build();

    let mut dirs = BTreeSet::new();
    let mut truncated = false;
    for entry_res in walker {
        let Ok(entry) = entry_res else {
            truncated = true;
            continue;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_dir()) {
            continue;
        }
        if dirs.len() >= max_dirs {
            truncated = true;
            break;
        }
        dirs.insert(entry.into_path());
    }
    Ok(WatchDirScan { dirs, truncated })
}

fn walk_non_git_with_lookahead(repo_root: &Path, stack: &Arc<IgnoreStack>) -> Vec<DiscoveredFile> {
    let mut files = Vec::new();
    let root_buf = repo_root.to_path_buf();
    let filter_stack = Arc::clone(stack);
    let walker = WalkBuilder::new(repo_root)
        .hidden(false)
        .git_ignore(true)
        .filter_entry(move |entry| {
            let name = entry.file_name().to_str();
            if matches!(name, Some(".git" | ".pm" | "target" | "node_modules")) {
                return false;
            }
            if entry.depth() > 0
                && entry.file_type().is_some_and(|ft| ft.is_dir())
                && let Ok(rel) = entry.path().strip_prefix(&root_buf)
            {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if filter_stack.is_dir_prunable(&rel_str) {
                    if fs::read_dir(entry.path())
                        .ok()
                        .and_then(|mut entries| entries.next())
                        .is_some()
                    {
                        filter_stack.record_pruned_dir(&rel_str);
                    }
                    return false;
                }
            }
            true
        })
        .build();

    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(repo_root) {
            let display_path = rel.to_string_lossy().replace('\\', "/");
            files.push(DiscoveredFile {
                display_path,
                path: entry.into_path(),
            });
        }
    }
    files.sort_by(|a, b| a.display_path.cmp(&b.display_path));
    files
}
