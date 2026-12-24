//! Zero-file PR gating via `--baseline-from-ref <git-ref>`.
//!
//! Reads blobs in RAM via `git cat-file` when single-file rules suffice.
//! Uses a detached `git worktree` with hooks off and Git Large File Storage
//! smudge skipped when cross-file checks need the full tree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs};

use kiban_core::cache::{CacheMode, default_cache_file};
use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{BaselineRow, Plan, StructuralBaseline};
#[cfg(feature = "duplicates")]
use kiban_duplicates::spst::{compute_ast_shape, enclosing_decl_name};
#[cfg(feature = "duplicates")]
use kiban_syntax::Point;
use kiban_syntax::lang::Language;
use kiban_syntax::{Parser, Tree};

use crate::engine::{CheckOptions, run_check};
use crate::files::FileScope;
use crate::suppressions::RatchetMode;

static WORKTREE_NONCE: AtomicU64 = AtomicU64::new(0);

/// Crash-safe temporary detached git worktree removed on drop.
#[derive(Debug)]
pub struct TempRefWorktree {
    repo_root: PathBuf,
    worktree_dir: PathBuf,
}

impl TempRefWorktree {
    /// Creates a detached worktree at `git_ref` with hooks off and Large File
    /// Storage (LFS) smudge skipped, after sweeping orphan directories.
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Eval`] when `git worktree add` fails.
    pub fn create(repo_root: &Path, git_ref: &str) -> Result<Self, KibanError> {
        let base_dir = worktree_cache_root(repo_root);
        sweep_stale_worktrees(repo_root, &base_dir);
        fs::create_dir_all(&base_dir).map_err(|err| KibanError::io(&base_dir, err))?;

        if git_ref.is_empty() || git_ref.starts_with('-') {
            return Err(KibanError::Eval(format!(
                "invalid git ref {git_ref:?}: ref must be non-empty and must not start with '-'"
            )));
        }

        let pid = process::id();
        let nonce = WORKTREE_NONCE.fetch_add(1, Ordering::Relaxed);
        let worktree_dir = base_dir.join(format!("ref-{pid}-{nonce}"));

        let output = Command::new("git")
            .current_dir(repo_root)
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "add",
                "--detach",
                "--quiet",
                "--end-of-options",
            ])
            .arg(&worktree_dir)
            .arg(git_ref)
            .output()
            .map_err(|err| KibanError::Eval(format!("failed to invoke git worktree add: {err}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(KibanError::Eval(format!(
                "git worktree add for {git_ref:?} failed: {}",
                stderr.trim()
            )));
        }

        Ok(Self {
            repo_root: repo_root.to_owned(),
            worktree_dir,
        })
    }

    /// Path to the checked-out detached worktree directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.worktree_dir
    }
}

impl Drop for TempRefWorktree {
    fn drop(&mut self) {
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "remove",
                "--force",
            ])
            .arg(&self.worktree_dir)
            .output();
        if self.worktree_dir.exists() {
            let _ = fs::remove_dir_all(&self.worktree_dir);
        }
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .args(["-c", "core.hooksPath=/dev/null", "worktree", "prune"])
            .output();
    }
}

/// Reads a single file blob from `git_ref` in RAM via `git cat-file -p`.
#[must_use]
pub fn read_git_blob_in_memory(repo_root: &Path, git_ref: &str, rel_path: &str) -> Option<String> {
    let spec = format!("{git_ref}:{rel_path}");
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["cat-file", "-p", &spec])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// Runs checks at `git_ref` and filters `head_diagnostics` through the 3-tier
/// baseline using Dice and longest common subsequence (LCS) tiebreaks.
///
/// # Errors
///
/// Fails with [`KibanError`] if `git_ref` cannot be checked out or evaluated.
pub fn filter_diagnostics_against_ref(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    git_ref: &str,
    head_diagnostics: Vec<Diagnostic>,
) -> Result<Vec<Diagnostic>, KibanError> {
    if head_diagnostics.is_empty() {
        return Ok(head_diagnostics);
    }

    let worktree = TempRefWorktree::create(repo_root, git_ref)?;
    let base_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Disabled,
        cache_file: None,
        remote_cache: None,
        selectors: options.selectors.clone(),
        include_generated: options.include_generated,
        on_unused_ignore: options.on_unused_ignore,
        on_missing_reason: options.on_missing_reason,
        on_unused_disable: options.on_unused_disable,
        ratchet_mode: RatchetMode::Check,
        timings: false,
        baseline_from_ref: None,
    };

    let base_report = run_check(worktree.path(), plan, &base_opts)?;
    let base_rows = build_baseline_rows(worktree.path(), &base_report.diagnostics);
    let baseline = StructuralBaseline::from_rows(base_rows);

    let head_rows = build_baseline_rows(repo_root, &head_diagnostics);
    let tiebreak_cfg = plan.resolve_tiebreak_config();
    let matches = baseline.match_rows(&head_rows, tiebreak_cfg);

    let mut fresh = Vec::new();
    for (diag, matched) in head_diagnostics.into_iter().zip(matches) {
        if matched.is_none() {
            fresh.push(diag);
        }
    }
    Ok(fresh)
}

fn build_baseline_rows(root: &Path, diagnostics: &[Diagnostic]) -> Vec<BaselineRow> {
    let mut parsed_cache: BTreeMap<&str, (String, Option<Tree>)> = BTreeMap::new();
    let mut parser = Parser::new();
    let mut rows = Vec::with_capacity(diagnostics.len());

    for diag in diagnostics {
        let (src, tree) = parsed_cache.entry(diag.path.as_str()).or_insert_with(|| {
            let source = fs::read_to_string(root.join(&diag.path)).unwrap_or_default();
            let parsed = Language::from_path(Path::new(&diag.path))
                .and_then(Language::try_grammar)
                .filter(|grammar| parser.set_language(grammar).is_ok())
                .and_then(|_| parser.parse(&source, None));
            (source, parsed)
        });
        let (scope, ast_shape) = extract_scope_and_shape(tree.as_ref(), src, diag.span.line);
        rows.push(BaselineRow::from_diagnostic(diag, src, scope, ast_shape));
    }
    rows
}

#[cfg(feature = "duplicates")]
fn extract_scope_and_shape(
    tree: Option<&Tree>,
    source: &str,
    line: usize,
) -> (Option<String>, u64) {
    let Some(tree) = tree else {
        return (None, 0);
    };
    let row = line.saturating_sub(1);
    let target = tree
        .root_node()
        .descendant_for_point_range(Point::new(row, 0), Point::new(row, 0))
        .unwrap_or_else(|| tree.root_node());
    let scope = enclosing_decl_name(target, source.as_bytes())
        .and_then(|bytes| str::from_utf8(bytes).ok().map(str::to_owned));
    let shape = compute_ast_shape(target);
    (scope, shape)
}

#[cfg(not(feature = "duplicates"))]
const fn extract_scope_and_shape(
    _tree: Option<&Tree>,
    _source: &str,
    _line: usize,
) -> (Option<String>, u64) {
    (None, 0)
}

fn worktree_cache_root(repo_root: &Path) -> PathBuf {
    default_cache_file(repo_root)
        .and_then(|file| file.parent().map(|p| p.join("worktrees")))
        .unwrap_or_else(|| env::temp_dir().join("kiban-worktrees"))
}

/// Removes orphaned PID-tagged temp worktree dirs left behind after a crash
/// under `panic = "abort"`.
pub fn sweep_stale_worktrees(repo_root: &Path, base_dir: &Path) {
    let Ok(entries) = fs::read_dir(base_dir) else {
        return;
    };
    let my_pid = process::id();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(rest) = name.strip_prefix("ref-") else {
            continue;
        };
        let Some((pid_str, _)) = rest.split_once('-') else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == my_pid || process_alive(pid, &path) {
            continue;
        }
        let _ = Command::new("git")
            .current_dir(repo_root)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "worktree",
                "remove",
                "--force",
            ])
            .arg(&path)
            .output();
        let _ = fs::remove_dir_all(&path);
    }
}

#[cfg(unix)]
fn process_alive(pid: u32, _path: &Path) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
        .is_ok_and(|out| out.status.success())
}

#[cfg(windows)]
fn process_alive(pid: u32, _path: &Path) -> bool {
    let pid_text = pid.to_string();
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid_text}"), "/NH"])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(&pid_text))
}

#[cfg(all(not(unix), not(windows)))]
fn process_alive(_pid: u32, path: &Path) -> bool {
    use std::io::Error;
    use std::time::Duration;

    // Without an OS process probe, retain only worktrees touched within the
    // last hour so abandoned crash directories are swept on subsequent runs.
    path.metadata()
        .and_then(|meta| meta.modified())
        .and_then(|mtime| mtime.elapsed().map_err(Error::other))
        .is_ok_and(|age| age < Duration::from_secs(3600))
}
