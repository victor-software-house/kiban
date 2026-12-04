use std::collections::BTreeSet;
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kiban_core::cache::{CacheMode, RemoteCacheConfig, RemoteCacheWrite};
use kiban_core::diagnostic::{OutputFormat, sort_diagnostics, write_diagnostics};
use kiban_core::error::KibanError;
use kiban_core::pack::{CompositePackSource, PackSource};
use kiban_core::plan::{Plan, TargetOs};
use kiban_engine::checks::{Selector, rule_selected};
use kiban_engine::engine::{CheckOptions, CheckReport, run_check};
use kiban_engine::files::{FileScope, discover_files};
use kiban_engine::fix::apply_fixes;
use kiban_luau::sandbox::evaluate_plan;
use kiban_luau::worker::{LuauCheckRequest, Phase2Budget, run_luau_checks};

use super::hooks::load_optional_plan;
use super::{current_host_os, resolve_root, write_pretty_json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixMode {
    CheckOnly,
    Apply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixPassStatus {
    Clean,
    FileErrors,
    Fatal,
}

struct CheckInvocation {
    root: Option<PathBuf>,
    profile: Option<String>,
    format: Option<OutputFormat>,
    cache_mode: CacheMode,
    cache_file: Option<PathBuf>,
    remote_cache: Option<RemoteCacheConfig>,
    changed_only: bool,
    fix_mode: FixMode,
    selectors: Vec<Selector>,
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
                "Usage: kiban check [--dir <path>] [--profile <name>] [--format terminal|github|json] [--fix] [--changed] [--no-cache] [--cache-file <path>] [--cache-url <url>] [--cache-write] [selector...]"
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

    let pack_source = CompositePackSource::for_repo(&repo_root);
    let Some(plan) = load_check_plan(&repo_root, &invocation.selectors, &pack_source, err) else {
        return ExitCode::FAILURE;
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
        scope: scope.clone(),
        cache_mode: invocation.cache_mode,
        cache_file: invocation.cache_file,
        remote_cache: invocation.remote_cache,
        selectors: invocation.selectors.clone(),
    };

    let mut report = match run_check(&repo_root, &plan, &options) {
        Ok(report) => report,
        Err(check_err) => {
            let _ = writeln!(err, "kiban check: {check_err}");
            return ExitCode::FAILURE;
        }
    };

    let mut fix_failed = false;
    if invocation.fix_mode == FixMode::Apply {
        match apply_fix_pass(&repo_root, &plan, &options, &mut report, err) {
            FixPassStatus::Clean => {}
            FixPassStatus::FileErrors => fix_failed = true,
            FixPassStatus::Fatal => return ExitCode::FAILURE,
        }
    }

    let luau_selection = LuauCheckSelection {
        profile: invocation.profile.as_deref(),
        selectors: &invocation.selectors,
        scope: &scope,
    };
    if !run_active_luau_checks(
        &repo_root,
        &plan,
        &pack_source,
        &luau_selection,
        &mut report,
        err,
    ) {
        return ExitCode::FAILURE;
    }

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
    if fix_failed || report.has_errors() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn load_check_plan(
    repo_root: &Path,
    selectors: &[Selector],
    pack_source: &dyn PackSource,
    err: &mut impl Write,
) -> Option<Plan> {
    let result = if selectors.is_empty() {
        evaluate_plan(repo_root, pack_source)
    } else {
        load_optional_plan(repo_root, pack_source)
    };
    match result {
        Ok(plan) => Some(plan),
        Err(plan_err) => {
            let _ = writeln!(err, "kiban check: {plan_err}");
            None
        }
    }
}

fn apply_fix_pass(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    report: &mut CheckReport,
    err: &mut impl Write,
) -> FixPassStatus {
    let fixed = match apply_fixes(repo_root, &report.diagnostics) {
        Ok(fixed) => fixed,
        Err(fix_err) => {
            let _ = writeln!(err, "kiban check: {fix_err}");
            return FixPassStatus::Fatal;
        }
    };
    if fixed.files_skipped > 0 {
        let _ = writeln!(
            err,
            "kiban check: skipped {} fix target(s) outside repository root",
            fixed.files_skipped
        );
    }
    for file_err in &fixed.errors {
        let _ = writeln!(err, "kiban check: {file_err}");
    }
    if fixed.edits_applied > 0 {
        match run_check(repo_root, plan, options) {
            Ok(updated) => *report = updated,
            Err(check_err) => {
                let _ = writeln!(err, "kiban check: {check_err}");
                return FixPassStatus::Fatal;
            }
        }
    }
    if fixed.errors.is_empty() {
        FixPassStatus::Clean
    } else {
        FixPassStatus::FileErrors
    }
}

struct LuauCheckSelection<'a> {
    profile: Option<&'a str>,
    selectors: &'a [Selector],
    scope: &'a FileScope,
}

fn run_active_luau_checks(
    repo_root: &Path,
    plan: &Plan,
    pack_source: &dyn PackSource,
    selection: &LuauCheckSelection<'_>,
    report: &mut CheckReport,
    err: &mut impl Write,
) -> bool {
    let active_luau_checks = select_luau_checks(
        plan,
        selection.profile,
        selection.selectors,
        current_host_os(),
    );
    if active_luau_checks.is_empty() {
        return true;
    }
    let repo_files = match discover_files(repo_root, &plan.repo.generated, selection.scope) {
        Ok(files) => files
            .into_iter()
            .map(|file| file.display_path)
            .collect::<Vec<_>>(),
        Err(file_err) => {
            let _ = writeln!(err, "kiban check: {file_err}");
            return false;
        }
    };
    let luau_diags = match run_luau_checks(&LuauCheckRequest {
        repo_root,
        plan,
        pack_source,
        check_ids: &active_luau_checks,
        repo_files: &repo_files,
        budget: Phase2Budget::default(),
    }) {
        Ok(diags) => diags,
        Err(worker_err) => {
            let _ = writeln!(err, "kiban check: {worker_err}");
            return false;
        }
    };
    report.diagnostics.extend(luau_diags);
    sort_diagnostics(&mut report.diagnostics);
    true
}

fn select_luau_checks(
    plan: &Plan,
    profile_name: Option<&str>,
    selectors: &[Selector],
    host_os: Option<TargetOs>,
) -> Vec<String> {
    let mut selected: Option<BTreeSet<&str>> = None;
    if let Some(name) = profile_name {
        let Some(spec) = plan.profiles.get(name) else {
            return Vec::new();
        };
        if let (Some(profile_os), Some(current)) = (spec.os, host_os)
            && profile_os != current
        {
            return Vec::new();
        }
        if !spec.run.iter().any(|entry| entry == "all") {
            selected = Some(spec.run.iter().map(String::as_str).collect());
        }
    }

    plan.active_callback_checks(host_os)
        .filter(|check| {
            selected
                .as_ref()
                .is_none_or(|set| set.contains(check.id.as_str()))
        })
        .filter(|check| selectors.is_empty() || rule_selected(plan, selectors, &check.id))
        .map(|check| check.id.clone())
        .collect()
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
    let mut cache_url: Option<String> = None;
    let mut cache_signing_key: Option<String> = None;
    let mut cache_write = RemoteCacheWrite::ReadOnly;
    let mut changed_only = false;
    let mut fix_mode = FixMode::CheckOnly;
    let mut selectors = Vec::new();

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return ParsedCheck::Help,
            "--no-cache" => cache_mode = CacheMode::Disabled,
            "--cache-write" => cache_write = RemoteCacheWrite::ReadWrite,
            "--changed" => changed_only = true,
            "--fix" => fix_mode = FixMode::Apply,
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
            "--cache-url" => match iter.next() {
                Some(val) => cache_url = Some(val),
                None => return ParsedCheck::UsageError("--cache-url requires a value".to_owned()),
            },
            "--cache-signing-key" => match iter.next() {
                Some(val) => cache_signing_key = Some(val),
                None => {
                    return ParsedCheck::UsageError(
                        "--cache-signing-key requires a value".to_owned(),
                    );
                }
            },
            other if other.starts_with('-') => {
                return ParsedCheck::UsageError(format!("unknown option '{other}'"));
            }
            selector => selectors.push(Selector::parse(selector)),
        }
    }

    let remote_cache = resolve_remote_cache_config(cache_url, cache_signing_key, cache_write);

    ParsedCheck::Run(CheckInvocation {
        root,
        profile,
        format,
        cache_mode,
        cache_file,
        remote_cache,
        changed_only,
        fix_mode,
        selectors,
    })
}

fn resolve_remote_cache_config(
    flag_url: Option<String>,
    flag_signing_key: Option<String>,
    flag_write: RemoteCacheWrite,
) -> Option<RemoteCacheConfig> {
    let endpoint = flag_url
        .or_else(|| env::var("KIBAN_CACHE_URL").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let signing_key = flag_signing_key
        .or_else(|| env::var("KIBAN_CACHE_SIGNING_KEY").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let token = env::var("KIBAN_CACHE_TOKEN").ok().filter(|s| !s.is_empty());
    let env_write = env::var("KIBAN_CACHE_WRITE").is_ok_and(|val| {
        matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    });
    let write = if flag_write == RemoteCacheWrite::ReadWrite || env_write {
        RemoteCacheWrite::ReadWrite
    } else {
        RemoteCacheWrite::ReadOnly
    };
    let timeout_ms = env::var("KIBAN_CACHE_TIMEOUT_MS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(RemoteCacheConfig::DEFAULT_TIMEOUT_MS);

    Some(RemoteCacheConfig {
        endpoint,
        token,
        signing_key,
        write,
        timeout_ms,
    })
}
