//! Command-line argument parsing and subcommand dispatch.

mod check;
mod hooks;
mod plan;

use std::env;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use kiban_core::plan::TargetOs;
use serde::Serialize;

use self::check::run_check_cmd;
use self::hooks::{run_commit_msg_cmd, run_hook_cmd};
use self::plan::run_plan;

/// Runs the `kiban` CLI with the given arguments and output writers.
pub fn run<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();
    match iter.next().as_deref() {
        None | Some("-h" | "--help" | "help") => {
            if write_help(out).is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some("-V" | "--version" | "version") => {
            if writeln!(out, "{}", crate::version_line()).is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some("plan") => run_plan(iter, out, err),
        Some("check") => run_check_cmd(iter, out, err),
        Some("commit-msg") => run_commit_msg_cmd(iter, out, err),
        Some("hook") => run_hook_cmd(iter, out, err),
        Some(other) => {
            let _ = writeln!(err, "kiban: unknown command '{other}'");
            ExitCode::from(2)
        }
    }
}

pub(super) fn resolve_root(
    root: Option<PathBuf>,
    cmd: &str,
    err: &mut impl Write,
) -> Option<PathBuf> {
    root.or_else(|| match env::current_dir() {
        Ok(dir) => Some(dir),
        Err(io_err) => {
            let _ = writeln!(err, "kiban {cmd}: cannot read current directory: {io_err}");
            None
        }
    })
}

pub(super) fn write_pretty_json<T: Serialize>(
    value: &T,
    cmd: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(rendered) => {
            if writeln!(out, "{rendered}").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(ser_err) => {
            let _ = writeln!(err, "kiban {cmd}: {ser_err}");
            ExitCode::FAILURE
        }
    }
}

pub(super) const fn current_host_os() -> Option<TargetOs> {
    if cfg!(target_os = "macos") {
        Some(TargetOs::Macos)
    } else if cfg!(target_os = "linux") {
        Some(TargetOs::Linux)
    } else {
        None
    }
}

fn write_help(out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "Usage: kiban <command>")?;
    writeln!(out)?;
    writeln!(out, "Commands:")?;
    writeln!(
        out,
        "  check       Run native rules and checks over repository files"
    )?;
    writeln!(
        out,
        "  commit-msg  Validate a commit message or Git revision range"
    )?;
    writeln!(
        out,
        "  hook        Run native Git pre-push hooks (head, pushed, lockfile)"
    )?;
    writeln!(
        out,
        "  plan        Evaluate Phase 1 config and print the plan or required tools"
    )?;
    writeln!(out, "  --version   Print the kiban version")
}
