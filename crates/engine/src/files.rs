//! Repository file discovery via `git ls-files -z` with `ignore` fallback.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use kiban_core::error::KibanError;

/// Controls which repository files `kiban check` scans.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FileScope {
    /// Scan every tracked and non-ignored file in the repository.
    #[default]
    All,
    /// Scan files changed relative to `base_branch` plus untracked files.
    Changed {
        /// Base Git branch name (defaults to `main` when absent).
        base_branch: Option<String>,
    },
}

/// One discovered regular file ready for parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFile {
    /// Repository-relative POSIX path.
    pub display_path: String,
    /// Filesystem path to read.
    pub path: PathBuf,
}

/// Discovers repository files, excluding `generated_globs`.
///
/// Uses `git ls-files -z` inside Git repositories and falls back to an
/// `ignore` directory walk when `.git` is absent.
///
/// # Errors
///
/// Fails with [`KibanError::Eval`] on invalid generated globs or Git command
/// errors.
pub fn discover_files(
    repo_root: &Path,
    generated_globs: &[String],
    scope: &FileScope,
) -> Result<Vec<DiscoveredFile>, KibanError> {
    let generated = compile_glob_set(generated_globs)?;
    let raw_rel_paths = if repo_root.join(".git").exists() {
        git_paths(repo_root, scope)?
    } else {
        walk_paths(repo_root)
    };

    let mut files = Vec::with_capacity(raw_rel_paths.len());
    for display_path in raw_rel_paths {
        if generated.is_match(&display_path) {
            continue;
        }
        let path = repo_root.join(&display_path);
        if path.is_file() {
            files.push(DiscoveredFile { display_path, path });
        }
    }
    files.sort_by(|a, b| a.display_path.cmp(&b.display_path));
    Ok(files)
}

/// Compiles a list of glob strings into a [`GlobSet`].
///
/// # Errors
///
/// Fails with [`KibanError::Eval`] if any glob pattern is invalid.
pub fn compile_glob_set(patterns: &[String]) -> Result<GlobSet, KibanError> {
    compile_glob_set_labeled(patterns, "glob")
}

/// Compiles a list of glob strings into a [`GlobSet`], using `label` in error
/// messages.
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] when `label != "glob"` or
/// [`KibanError::Eval`] if any glob pattern is invalid.
pub fn compile_glob_set_labeled(patterns: &[String], label: &str) -> Result<GlobSet, KibanError> {
    let mut builder = GlobSetBuilder::new();
    for raw in patterns {
        let glob = Glob::new(raw).map_err(|err| {
            let msg = format!("invalid {label} {raw:?}: {err}");
            if label == "glob" { KibanError::Eval(msg) } else { KibanError::Plan(msg) }
        })?;
        builder.add(glob);
    }
    builder.build().map_err(|err| {
        let msg = format!("failed to compile {label}s: {err}");
        if label == "glob" { KibanError::Eval(msg) } else { KibanError::Plan(msg) }
    })
}

fn git_paths(repo_root: &Path, scope: &FileScope) -> Result<BTreeSet<String>, KibanError> {
    match scope {
        FileScope::All => run_git_z(
            repo_root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        ),
        FileScope::Changed { base_branch } => {
            let mut out = BTreeSet::new();
            let base = base_branch.as_deref().unwrap_or("main");
            let range = format!("{base}...HEAD");
            if let Ok(committed) = run_git_z(repo_root, &["diff", "--name-only", "-z", &range]) {
                out.extend(committed);
            }
            out.extend(run_git_z(repo_root, &["diff", "--name-only", "-z"])?);
            out.extend(run_git_z(
                repo_root,
                &["diff", "--name-only", "-z", "--cached"],
            )?);
            out.extend(run_git_z(
                repo_root,
                &["ls-files", "-z", "--others", "--exclude-standard"],
            )?);
            Ok(out)
        }
    }
}

fn run_git_z(repo_root: &Path, args: &[&str]) -> Result<BTreeSet<String>, KibanError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to run git {}: {err}", args.join(" "))))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KibanError::Eval(format!(
            "git {} failed ({}): {}",
            args.join(" "),
            output.status,
            stderr.trim()
        )));
    }
    let mut paths = BTreeSet::new();
    for raw in output.stdout.split(|&b| b == 0) {
        if raw.is_empty() {
            continue;
        }
        if let Ok(rel) = str::from_utf8(raw) {
            paths.insert(rel.replace('\\', "/"));
        }
    }
    Ok(paths)
}

fn walk_paths(repo_root: &Path) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let walker = WalkBuilder::new(repo_root)
        .hidden(false)
        .git_ignore(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_str();
            !matches!(name, Some(".git" | ".pm" | "target" | "node_modules"))
        })
        .build();
    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(repo_root) {
            paths.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    paths
}
