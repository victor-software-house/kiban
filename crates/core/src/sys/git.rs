//! Single launch module for Git subprocesses with argument validation and
//! uniform error reporting.

#[cfg(test)]
mod tests;

use std::{
    collections::BTreeSet,
    path::Path,
    process::{Child, Command, Stdio},
};

use crate::error::KibanError;

/// Rejects empty refs and option-like refs starting with `-`.
///
/// # Errors
///
/// Returns [`KibanError::InvalidSetting`] when `git_ref` is empty or starts
/// with `-`.
pub fn validate_ref_arg(git_ref: &str) -> Result<&str, KibanError> {
    if git_ref.is_empty() || git_ref.starts_with('-') {
        return Err(KibanError::invalid_setting(
            "git ref",
            git_ref,
            "a non-empty ref not starting with '-'",
        ));
    }
    Ok(git_ref)
}

/// Builds a `git` [`Command`] rooted at `repo_root` with null standard input.
#[must_use]
pub fn command(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root).stdin(Stdio::null());
    cmd
}

/// Executes a configured `git` [`Command`] and returns raw UTF-8 stdout.
///
/// # Errors
///
/// Returns [`KibanError::Subprocess`] when spawning fails, `git` exits
/// non-zero, or stdout contains invalid UTF-8 bytes.
pub fn run_command(cmd: &mut Command, label: &str) -> Result<String, KibanError> {
    let output = cmd
        .output()
        .map_err(|err| KibanError::subprocess(format!("git {label}"), err))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        let reason = if detail.is_empty() {
            output.status.to_string()
        } else {
            format!("{}: {detail}", output.status)
        };
        return Err(KibanError::subprocess(format!("git {label}"), reason));
    }
    String::from_utf8(output.stdout)
        .map_err(|err| KibanError::subprocess(format!("git {label}"), err))
}

/// Runs `git` in `repo_root` with `args` and returns raw UTF-8 stdout.
///
/// # Errors
///
/// Returns [`KibanError::Subprocess`] when spawning fails or `git` exits
/// non-zero.
pub fn raw_stdout(repo_root: &Path, args: &[&str]) -> Result<String, KibanError> {
    let mut cmd = command(repo_root);
    cmd.args(args);
    run_command(&mut cmd, &args.join(" "))
}

/// Runs `git` in `repo_root` with `args` and returns trimmed UTF-8 stdout.
///
/// # Errors
///
/// Returns [`KibanError::Subprocess`] when spawning fails or `git` exits
/// non-zero.
pub fn stdout(repo_root: &Path, args: &[&str]) -> Result<String, KibanError> {
    Ok(raw_stdout(repo_root, args)?.trim().to_owned())
}

/// Runs `git` in `repo_root` with `args` and returns `true` on exit code 0.
#[must_use]
pub fn status_ok(repo_root: &Path, args: &[&str]) -> bool {
    command(repo_root)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Runs a null-delimited (`-z`) `git` command and returns normalized relative
/// paths.
///
/// # Errors
///
/// Returns [`KibanError::Subprocess`] when spawning fails or `git` exits
/// non-zero.
pub fn nul_paths(repo_root: &Path, args: &[&str]) -> Result<BTreeSet<String>, KibanError> {
    let output = command(repo_root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| KibanError::subprocess(format!("git {}", args.join(" ")), err))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KibanError::subprocess(
            format!("git {}", args.join(" ")),
            format!("{}: {}", output.status, stderr.trim()),
        ));
    }
    Ok(parse_nul_paths(&output.stdout))
}

/// Parses null-delimited Git path output into forward-slash normalized paths.
#[must_use]
pub fn parse_nul_paths(bytes: &[u8]) -> BTreeSet<String> {
    bytes
        .split(|&b| b == 0)
        .filter(|raw| !raw.is_empty())
        .filter_map(|raw| str::from_utf8(raw).ok())
        .map(|rel| rel.replace('\\', "/"))
        .collect()
}

/// Spawns `git` in `repo_root` with piped stdout and null stdin/stderr.
///
/// # Errors
///
/// Returns [`KibanError::Subprocess`] when spawning fails.
pub fn spawn_stdout(repo_root: &Path, args: &[&str]) -> Result<Child, KibanError> {
    command(repo_root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| KibanError::subprocess(format!("git {}", args.join(" ")), err))
}

/// Spawns `git` in `repo_root` with piped stdin and stdout (for batch commands
/// such as `cat-file --batch`).
///
/// # Errors
///
/// Returns [`KibanError::Subprocess`] when spawning fails.
pub fn spawn_piped(repo_root: &Path, args: &[&str]) -> Result<Child, KibanError> {
    Command::new("git")
        .current_dir(repo_root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| KibanError::subprocess(format!("git {}", args.join(" ")), err))
}
