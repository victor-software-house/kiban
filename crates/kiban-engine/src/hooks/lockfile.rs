use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs};

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::Severity;

use super::{
    HOOK_LOCKFILE_RULE, git_raw_stdout, git_stdout, is_all_zero_sha, known_remote_commit,
    parse_pre_push_lines,
};
use crate::checks::file_diag;

const LOCK_INPUT_PATHSPECS: &[&str] = &[
    "mise.toml",
    "mise.*.toml",
    "mise.lock",
    "mise.*.lock",
    ".miserc.toml",
    ".config/mise",
    "mise-tasks",
];

static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Distinguishes a `pre-push` hook run from a manual working-tree run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockfileCaller {
    /// Manual run: empty stdin checks the working tree in place.
    Hand,
    /// Git `pre-push` wrapper: empty stdin means nothing is pushed and exits 0.
    PrePush,
}

/// Runs the `hooks:lockfile` check matching `hooks/lockfile.sh`.
///
/// Each unique tree of mise lock inputs runs once in a clean worktree.
/// `mise lock` runs isolated from user configs and `*.local.toml`.
///
/// # Errors
///
/// Returns [`KibanError`] if `git` or `mise` fails, or if the repo path
/// contains `:` or `\`.
pub fn run_hook_lockfile(
    repo_root: &Path,
    caller: LockfileCaller,
    stdin_text: &str,
) -> Result<Vec<Diagnostic>, KibanError> {
    let scratch = ScratchDir::create(repo_root)?;
    let refs = parse_pre_push_lines(stdin_text);

    if refs.is_empty() {
        if caller == LockfileCaller::PrePush {
            return Ok(Vec::new());
        }
        let changed = check_tree(repo_root, scratch.config_dir(), KeepGitEnv::Keep)?;
        if changed.is_empty() {
            return Ok(Vec::new());
        }
        return Ok(vec![file_diag(
            HOOK_LOCKFILE_RULE,
            "mise.lock",
            Severity::Error,
            format!(
                "lockfiles differ from HEAD after mise lock ({}); review the change and commit it",
                changed.join(", ")
            ),
            None,
        )]);
    }

    let empty_tree = git_empty_tree_hash(repo_root)?;
    let mut seen_keys = BTreeSet::new();
    let mut out = Vec::new();

    for entry in &refs {
        if is_all_zero_sha(&entry.local_sha) {
            continue;
        }
        let known = known_remote_commit(repo_root, &entry.remote_sha);
        let commit_lines = rev_list_parents(repo_root, &entry.local_sha, known.as_deref())?;
        if commit_lines.is_empty() {
            continue;
        }
        let Ok(tip) = git_stdout(
            repo_root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{}^{{commit}}", entry.local_sha),
            ],
        ) else {
            continue;
        };

        for line in commit_lines {
            let mut parts = line.split_whitespace();
            let Some(commit) = parts.next() else {
                continue;
            };
            let parent = parts.next();
            let second_parent = parts.next();

            if second_parent.is_none()
                && let Some(parent_sha) = parent
                && commit != tip
                && !commit_touches_lock_inputs(repo_root, parent_sha, commit)?
            {
                continue;
            }

            let key = lock_inputs_key(repo_root, &empty_tree, commit)?;
            if !seen_keys.insert(key) {
                continue;
            }

            let worktree = scratch.worktree_path(commit);
            add_detached_worktree(repo_root, &worktree, commit)?;
            let check_result = check_tree(&worktree, scratch.config_dir(), KeepGitEnv::Unset);
            let remove_result = remove_worktree(repo_root, &worktree);
            let changed = check_result?;
            remove_result?;

            if !changed.is_empty() {
                let short = &commit[..commit.len().min(7)];
                out.push(file_diag(
                    HOOK_LOCKFILE_RULE,
                    "mise.lock",
                    Severity::Error,
                    format!(
                        "{}: lockfiles differ from commit {short} after mise lock ({}); run mise run hooks:lockfile, review the change, and commit it",
                        entry.local_ref,
                        changed.join(", ")
                    ),
                    None,
                ));
            }
        }
    }

    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeepGitEnv {
    Keep,
    Unset,
}

fn check_tree(
    tree_dir: &Path,
    isolated_config_dir: &Path,
    git_env: KeepGitEnv,
) -> Result<Vec<String>, KibanError> {
    let canonical = tree_dir
        .canonicalize()
        .map_err(|err| KibanError::io(tree_dir, err))?;
    let root_str = canonical.to_string_lossy();
    if root_str.contains(':') {
        return Err(KibanError::Eval(format!(
            "{root_str} contains ':', which MISE_IGNORED_CONFIG_PATHS splits on"
        )));
    }
    if root_str.contains('\\') {
        return Err(KibanError::Eval(format!(
            "{root_str} contains a backslash, which the ignore glob reads as an escape"
        )));
    }

    let ignore_pattern = format!("{}/**/*.local.toml", escape_glob_root(&root_str));
    let base_configs = git_ls_files(
        tree_dir,
        &["mise.toml", ".config/mise/config.toml"],
        git_env,
    )?;
    let base_lockfiles = git_ls_files(tree_dir, &["mise.lock", ".config/mise/mise.lock"], git_env)?;
    let configs = git_ls_files(tree_dir, &["mise.*.toml"], git_env)?;
    let mut locked = vec!["mise.lock".to_owned(), ".config/mise/mise.lock".to_owned()];

    if !base_configs.is_empty() && !base_lockfiles.is_empty() {
        run_lock_for_profile(
            tree_dir,
            isolated_config_dir,
            &root_str,
            &ignore_pattern,
            None,
        )?;
    }

    for config in configs {
        let Some(profile) = config
            .strip_prefix("mise.")
            .and_then(|rest| rest.strip_suffix(".toml"))
        else {
            continue;
        };
        if profile == "hooks"
            || profile == "local"
            || Path::new(profile)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("local"))
        {
            continue;
        }
        run_lock_for_profile(
            tree_dir,
            isolated_config_dir,
            &root_str,
            &ignore_pattern,
            Some(profile),
        )?;
        locked.push(format!("mise.{profile}.lock"));
    }

    git_status_locked(tree_dir, &locked, git_env)
}

fn run_lock_for_profile(
    tree_dir: &Path,
    isolated_config_dir: &Path,
    root_str: &str,
    ignore_pattern: &str,
    profile: Option<&str>,
) -> Result<(), KibanError> {
    let platforms_raw = run_isolated_mise(
        tree_dir,
        isolated_config_dir,
        root_str,
        ignore_pattern,
        profile,
        &["settings", "get", "lockfile_platforms"],
    )?;
    let platforms: String = platforms_raw
        .chars()
        .filter(|ch| !matches!(ch, '[' | ']' | '"' | ' ' | '\n' | '\r'))
        .collect();
    if platforms.is_empty() {
        let label = profile.map_or_else(
            || "the base mise config".to_owned(),
            |name| format!("the {name} profile"),
        );
        return Err(KibanError::Eval(format!(
            "lockfile_platforms is empty in {label}; list the platforms in mise.toml"
        )));
    }
    run_isolated_mise(
        tree_dir,
        isolated_config_dir,
        root_str,
        ignore_pattern,
        profile,
        &["lock", "--platform", &platforms],
    )?;
    Ok(())
}

fn run_isolated_mise(
    cwd: &Path,
    config_dir: &Path,
    trusted_root: &str,
    ignore_pattern: &str,
    profile: Option<&str>,
    args: &[&str],
) -> Result<String, KibanError> {
    let mut cmd = Command::new("mise");
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .env("MISE_CONFIG_DIR", config_dir)
        .env("MISE_SYSTEM_CONFIG_DIR", config_dir)
        .env("MISE_TRUSTED_CONFIG_PATHS", trusted_root)
        .env("MISE_IGNORED_CONFIG_PATHS", ignore_pattern);
    match profile {
        Some(name) => {
            cmd.env("MISE_ENV", name);
        }
        None => {
            cmd.env_remove("MISE_ENV");
        }
    }
    let output = cmd
        .args(args)
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to execute mise: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        let label = profile.map_or_else(
            || "base config".to_owned(),
            |name| format!("profile {name}"),
        );
        return Err(KibanError::Eval(format!(
            "mise {} failed in {label}: {detail}",
            args.join(" ")
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_ls_files(
    tree_dir: &Path,
    patterns: &[&str],
    git_env: KeepGitEnv,
) -> Result<Vec<String>, KibanError> {
    let mut args = vec!["ls-files", "--"];
    args.extend_from_slice(patterns);
    let out = run_git_in_tree(tree_dir, &args, git_env)?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

fn git_status_locked(
    tree_dir: &Path,
    locked: &[String],
    git_env: KeepGitEnv,
) -> Result<Vec<String>, KibanError> {
    let mut args: Vec<&str> = vec!["status", "--porcelain", "--untracked-files=all", "--"];
    for item in locked {
        args.push(item.as_str());
    }
    let out = run_git_in_tree(tree_dir, &args, git_env)?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

fn run_git_in_tree(
    tree_dir: &Path,
    args: &[&str],
    git_env: KeepGitEnv,
) -> Result<String, KibanError> {
    let mut cmd = Command::new("git");
    cmd.current_dir(tree_dir).stdin(Stdio::null()).args(args);
    if git_env == KeepGitEnv::Unset {
        cmd.env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
    }
    let output = cmd
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to run git {}: {err}", args.join(" "))))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KibanError::Eval(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_empty_tree_hash(repo_root: &Path) -> Result<String, KibanError> {
    let child = Command::new("git")
        .current_dir(repo_root)
        .stdin(Stdio::null())
        .args(["hash-object", "-t", "tree", "--stdin"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| KibanError::Eval(format!("failed to spawn git hash-object: {err}")))?;
    let output = child
        .wait_with_output()
        .map_err(|err| KibanError::Eval(format!("git hash-object wait failed: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KibanError::Eval(format!(
            "git hash-object failed: {}",
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn rev_list_parents(
    repo_root: &Path,
    sha: &str,
    known: Option<&str>,
) -> Result<Vec<String>, KibanError> {
    let mut args = vec![
        "rev-list",
        "--reverse",
        "--parents",
        sha,
        "--not",
        "--remotes",
    ];
    if let Some(rem) = known {
        args.push(rem);
    }
    let out = git_stdout(repo_root, &args)?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

fn commit_touches_lock_inputs(
    repo_root: &Path,
    parent: &str,
    commit: &str,
) -> Result<bool, KibanError> {
    let mut args = vec![
        "diff-tree",
        "--no-commit-id",
        "--name-only",
        "-r",
        parent,
        commit,
        "--",
    ];
    args.extend_from_slice(LOCK_INPUT_PATHSPECS);
    let out = git_stdout(repo_root, &args)?;
    Ok(!out.is_empty())
}

fn lock_inputs_key(repo_root: &Path, empty_tree: &str, commit: &str) -> Result<String, KibanError> {
    let mut args = vec![
        "diff-tree",
        "-r",
        "--no-commit-id",
        empty_tree,
        commit,
        "--",
    ];
    args.extend_from_slice(LOCK_INPUT_PATHSPECS);
    let listing = git_raw_stdout(repo_root, &args)?;
    Ok(blake3::hash(listing.as_bytes()).to_hex().to_string())
}

fn add_detached_worktree(
    repo_root: &Path,
    worktree: &Path,
    commit: &str,
) -> Result<(), KibanError> {
    let tree_str = worktree.to_string_lossy();
    let _ = git_stdout(
        repo_root,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--quiet",
            "--detach",
            &tree_str,
            commit,
        ],
    )?;
    Ok(())
}

fn remove_worktree(repo_root: &Path, worktree: &Path) -> Result<(), KibanError> {
    let tree_str = worktree.to_string_lossy();
    let _ = git_stdout(repo_root, &["worktree", "remove", "--force", &tree_str])?;
    Ok(())
}

fn escape_glob_root(root: &str) -> String {
    let mut out = String::with_capacity(root.len());
    for ch in root.chars() {
        if matches!(ch, '[' | '*' | '?' | '{' | '}') {
            out.push('[');
            out.push(ch);
            out.push(']');
        } else {
            out.push(ch);
        }
    }
    out
}

struct ScratchDir {
    repo_root: PathBuf,
    dir: PathBuf,
    config: PathBuf,
}

impl ScratchDir {
    fn create(repo_root: &Path) -> Result<Self, KibanError> {
        let id = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kiban-lockfile-{}-{id}", process::id()));
        let config = dir.join("config");
        fs::create_dir_all(&config).map_err(|err| KibanError::io(&config, err))?;
        Ok(Self {
            repo_root: repo_root.to_path_buf(),
            dir,
            config,
        })
    }

    fn config_dir(&self) -> &Path {
        &self.config
    }

    fn worktree_path(&self, commit: &str) -> PathBuf {
        self.dir.join(commit)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        let _ = Command::new("git")
            .current_dir(&self.repo_root)
            .stdin(Stdio::null())
            .args(["worktree", "prune"])
            .output();
    }
}
