//! `kiban check` CLI subcommand.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use kiban_core::cache::CacheMode;
use kiban_core::diagnostic::{OutputFormat, write_diagnostics};
use kiban_core::error::KibanError;
use kiban_core::pack::BuiltinPackSource;
use kiban_core::plan::Plan;
use kiban_engine::engine::{CheckOptions, run_check};
use kiban_engine::files::FileScope;
use kiban_luau::sandbox::evaluate_plan;

use super::{resolve_root, write_pretty_json};

struct CheckInvocation {
    root: Option<PathBuf>,
    profile: Option<String>,
    format: Option<OutputFormat>,
    cache_mode: CacheMode,
    cache_file: Option<PathBuf>,
    changed_only: bool,
}

enum ParsedCheck {
    Help,
    Run(CheckInvocation),
    UsageError(String),
}

pub(super) fn run_check_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let invocation = match parse_check_args(args) {
        ParsedCheck::Help => {
            if writeln!(
                out,
                "Usage: kiban check [--dir <path>] [--profile <name>] [--format terminal|github|json] [--changed] [--no-cache] [--cache-file <path>]"
            )
            .is_err()
            {
                return ExitCode::FAILURE;
            }
            return ExitCode::SUCCESS;
        }
        ParsedCheck::UsageError(message) => {
            let _ = writeln!(err, "kiban check: {message}");
            return ExitCode::from(2);
        }
        ParsedCheck::Run(inv) => inv,
    };

    let Some(repo_root) = resolve_root(invocation.root, "check", err) else {
        return ExitCode::FAILURE;
    };

    let plan = match evaluate_plan(&repo_root, &BuiltinPackSource) {
        Ok(plan) => plan,
        Err(plan_err) => {
            let _ = writeln!(err, "kiban check: {plan_err}");
            return ExitCode::FAILURE;
        }
    };

    let format = match resolve_format(&plan, invocation.profile.as_deref(), invocation.format) {
        Ok(fmt) => fmt,
        Err(fmt_err) => {
            let _ = writeln!(err, "kiban check: {fmt_err}");
            return ExitCode::from(2);
        }
    };

    let scope = if invocation.changed_only {
        FileScope::Changed {
            base_branch: plan.repo.default_branch.clone(),
        }
    } else {
        FileScope::All
    };

    let options = CheckOptions {
        scope,
        cache_mode: invocation.cache_mode,
        cache_file: invocation.cache_file,
    };

    let report = match run_check(&repo_root, &plan, &options) {
        Ok(report) => report,
        Err(check_err) => {
            let _ = writeln!(err, "kiban check: {check_err}");
            return ExitCode::FAILURE;
        }
    };

    let write_code = if format == OutputFormat::Json {
        write_pretty_json(&report, "check", out, err)
    } else if write_diagnostics(&report.diagnostics, format, out).is_err() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    };

    if write_code != ExitCode::SUCCESS {
        return write_code;
    }
    if report.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn resolve_format(
    plan: &Plan,
    profile: Option<&str>,
    explicit: Option<OutputFormat>,
) -> Result<OutputFormat, KibanError> {
    if let Some(fmt) = explicit {
        return Ok(fmt);
    }
    if let Some(name) = profile {
        let spec = plan
            .profiles
            .get(name)
            .ok_or_else(|| KibanError::Plan(format!("unknown profile {name:?}")))?;
        if let Some(raw) = &spec.format {
            return OutputFormat::parse(raw);
        }
    }
    Ok(OutputFormat::Terminal)
}

fn parse_check_args<I>(args: I) -> ParsedCheck
where
    I: IntoIterator<Item = String>,
{
    let mut root: Option<PathBuf> = None;
    let mut profile: Option<String> = None;
    let mut format: Option<OutputFormat> = None;
    let mut cache_mode = CacheMode::Enabled;
    let mut cache_file: Option<PathBuf> = None;
    let mut changed_only = false;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return ParsedCheck::Help,
            "--no-cache" => cache_mode = CacheMode::Disabled,
            "--changed" => changed_only = true,
            "--dir" => match iter.next() {
                Some(val) => root = Some(PathBuf::from(val)),
                None => return ParsedCheck::UsageError("--dir requires a value".to_owned()),
            },
            "--profile" => match iter.next() {
                Some(val) => profile = Some(val),
                None => return ParsedCheck::UsageError("--profile requires a value".to_owned()),
            },
            "--format" => match iter.next() {
                Some(val) => match OutputFormat::parse(&val) {
                    Ok(parsed) => format = Some(parsed),
                    Err(err) => return ParsedCheck::UsageError(err.to_string()),
                },
                None => return ParsedCheck::UsageError("--format requires a value".to_owned()),
            },
            "--cache-file" => match iter.next() {
                Some(val) => cache_file = Some(PathBuf::from(val)),
                None => return ParsedCheck::UsageError("--cache-file requires a value".to_owned()),
            },
            other => return ParsedCheck::UsageError(format!("unknown option '{other}'")),
        }
    }

    ParsedCheck::Run(CheckInvocation {
        root,
        profile,
        format,
        cache_mode,
        cache_file,
        changed_only,
    })
}
