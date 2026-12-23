//! Native Git pre-push hooks (`head`, `pushed`, and `lockfile`).

mod lockfile;

use std::path::Path;
use std::process::{Command, Stdio};

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};

pub use self::lockfile::{LockfileCaller, run_hook_lockfile};
use crate::checks::commit_msg::{
    CommentHandling, CommitMsgConfig, validate_commit_message_with_mode,
};
use crate::checks::file_diag;

/// Rule ID emitted by `kiban hook head`.
pub const HOOK_HEAD_RULE: &str = "hooks/head";
/// Rule ID emitted by `kiban hook pushed` secret scans.
pub const HOOK_PUSHED_RULE: &str = "hooks/pushed";
/// Rule ID emitted by `kiban hook lockfile`.
pub const HOOK_LOCKFILE_RULE: &str = "hooks/lockfile";

/// Controls whether `kiban hook pushed` invokes `gitleaks` beside native
/// commit-message validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretScan {
    /// Run `gitleaks git --redact --no-banner` over pushed revisions.
    Gitleaks,
    /// Skip `gitleaks` (for offline tests or repos running another scanner).
    Skip,
}

/// One parsed line from Git's `pre-push` stdin stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrePushRef {
    /// Local ref name (for example `refs/heads/main`).
    pub local_ref: String,
    /// Local object SHA (all zeroes for a ref deletion).
    pub local_sha: String,
    /// Remote ref name.
    pub remote_ref: String,
    /// Remote object SHA (all zeroes when creating a remote ref).
    pub remote_sha: String,
}

/// Parses Git `pre-push` stdin lines (`<lref> <lsha> <rref> <rsha>`).
#[must_use]
pub fn parse_pre_push_lines(stdin_text: &str) -> Vec<PrePushRef> {
    let mut out = Vec::new();
    for raw in stdin_text.lines() {
        let mut parts = raw.split_whitespace();
        let Some(local_ref) = parts.next() else {
            continue;
        };
        let Some(local_sha) = parts.next() else {
            continue;
        };
        let remote_ref = parts.next().unwrap_or("");
        let remote_sha = parts.next().unwrap_or("");
        out.push(PrePushRef {
            local_ref: local_ref.to_owned(),
            local_sha: local_sha.to_owned(),
            remote_ref: remote_ref.to_owned(),
            remote_sha: remote_sha.to_owned(),
        });
    }
    out
}

/// Runs the native `hooks:head` check: ensures every pushed ref sending new
/// commits points at `HEAD` and no tracked working-tree files differ from
/// `HEAD`.
///
/// # Errors
///
/// Fails with [`KibanError`] when invoking `git` fails.
pub fn run_hook_head(repo_root: &Path, stdin_text: &str) -> Result<Vec<Diagnostic>, KibanError> {
    let refs = parse_pre_push_lines(stdin_text);
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    let head = git_stdout(repo_root, &["rev-parse", "HEAD"])?;
    let mut sends_new = false;
    let mut out = Vec::new();

    for entry in &refs {
        if is_all_zero_sha(&entry.local_sha) {
            continue;
        }
        let known = known_remote_commit(repo_root, &entry.remote_sha);
        let new_commits =
            pushed_rev_list(repo_root, &entry.local_sha, known.as_deref(), RevLimit::One)?;
        if new_commits.is_empty() {
            continue;
        }
        let target_commit = git_stdout(
            repo_root,
            &["rev-parse", &format!("{}^{{commit}}", entry.local_sha)],
        )?;
        if target_commit != head {
            out.push(file_diag(
                HOOK_HEAD_RULE,
                ".git/HEAD",
                Severity::Error,
                format!(
                    "{} is not the checked-out commit, and the pre-push file checks read the checkout; check out {} and push again",
                    entry.local_ref, entry.local_ref
                ),
                None,
            ));
            return Ok(out);
        }
        sends_new = true;
    }

    if !sends_new {
        return Ok(out);
    }

    let changed = git_stdout(repo_root, &["diff", "--name-only", "HEAD"])?;
    if !changed.is_empty() {
        let files: Vec<&str> = changed.lines().filter(|l| !l.trim().is_empty()).collect();
        out.push(file_diag(
            HOOK_HEAD_RULE,
            files.first().copied().unwrap_or(".git/HEAD"),
            Severity::Error,
            format!(
                "tracked files differ from the pushed commit ({}); commit or restore them, then push again",
                files.join(", ")
            ),
            None,
        ));
    }

    Ok(out)
}

/// Runs the native `hooks:pushed` check over every pushed commit: validates
/// commit messages with the built-in `git/commit-msg` engine and optionally
/// scans commit history with `gitleaks`.
///
/// Scans every ref before returning so a commit-message error never hides a
/// secret leak.
///
/// # Errors
///
/// Fails with [`KibanError`] when invoking `git` or `gitleaks` fails to start.
pub fn run_hook_pushed(
    repo_root: &Path,
    plan: &Plan,
    stdin_text: &str,
    secret_scan: SecretScan,
) -> Result<Vec<Diagnostic>, KibanError> {
    let refs = parse_pre_push_lines(stdin_text);
    let commit_cfg = CommitMsgConfig::from_plan(plan)?;
    let mut out = Vec::new();

    for entry in &refs {
        if is_all_zero_sha(&entry.local_sha) {
            continue;
        }
        let known = known_remote_commit(repo_root, &entry.remote_sha);
        let commits =
            pushed_rev_list(repo_root, &entry.local_sha, known.as_deref(), RevLimit::All)?;
        if commits.is_empty() {
            continue;
        }

        if secret_scan == SecretScan::Gitleaks {
            let log_opts = known.as_deref().map_or_else(
                || format!("{} --not --remotes", entry.local_sha),
                |rem| format!("{} --not --remotes {rem}", entry.local_sha),
            );
            let output = Command::new("gitleaks")
                .current_dir(repo_root)
                .stdin(Stdio::null())
                .args([
                    "git",
                    "--redact",
                    "--no-banner",
                    &format!("--log-opts={log_opts}"),
                ])
                .output()
                .map_err(|err| KibanError::Eval(format!("failed to execute gitleaks: {err}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let detail = stderr
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("gitleaks detected a potential secret in pushed commits");
                out.push(file_diag(
                    HOOK_PUSHED_RULE,
                    &entry.local_ref,
                    Severity::Error,
                    detail.to_owned(),
                    None,
                ));
            }
        }

        for sha in commits {
            let raw_msg = git_raw_stdout(repo_root, &["log", "-1", "--format=%B", &sha])?;
            let short = sha.get(..7).unwrap_or(&sha);
            out.extend(validate_commit_message_with_mode(
                short,
                &raw_msg,
                &commit_cfg,
                CommentHandling::Keep,
            ));
        }
    }

    Ok(out)
}

pub(super) fn is_all_zero_sha(sha: &str) -> bool {
    sha.is_empty() || sha.bytes().all(|b| b == b'0')
}

pub(super) fn known_remote_commit(repo_root: &Path, remote_sha: &str) -> Option<String> {
    if is_all_zero_sha(remote_sha) {
        return None;
    }
    let ok = Command::new("git")
        .current_dir(repo_root)
        .stdin(Stdio::null())
        .args(["cat-file", "-e", &format!("{remote_sha}^{{commit}}")])
        .output()
        .is_ok_and(|out| out.status.success());
    ok.then(|| remote_sha.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevLimit {
    One,
    All,
}

fn pushed_rev_list(
    repo_root: &Path,
    tip: &str,
    known: Option<&str>,
    limit: RevLimit,
) -> Result<Vec<String>, KibanError> {
    let mut args = vec!["rev-list", "--topo-order"];
    if limit == RevLimit::One {
        args.push("-n");
        args.push("1");
    }
    args.push(tip);
    args.push("--not");
    args.push("--remotes");
    if let Some(rem) = known {
        args.push(rem);
    }
    let text = git_stdout(repo_root, &args)?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

pub(super) fn git_stdout(repo_root: &Path, args: &[&str]) -> Result<String, KibanError> {
    let raw = git_raw_stdout(repo_root, args)?;
    Ok(raw.trim().to_owned())
}

/// Runs `git` in `repo_root` with `args` and returns raw UTF-8 stdout.
///
/// # Errors
///
/// Fails with [`KibanError::Eval`] when spawning `git` fails or `git` exits
/// with a non-zero status.
pub fn git_raw_stdout(repo_root: &Path, args: &[&str]) -> Result<String, KibanError> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root).stdin(Stdio::null()).args(args);
    run_git_command(&mut cmd, &args.join(" "))
}

pub(super) fn run_git_command(cmd: &mut Command, label: &str) -> Result<String, KibanError> {
    let output = cmd
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to run git {label}: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KibanError::Eval(format!(
            "git {label} failed: {}",
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
