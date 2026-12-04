use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use kiban_core::pack::CompositePackSource;
use kiban_core::trust::TrustLevel;
use kiban_engine::files::{FileScope, discover_files};
use kiban_engine::fix::format_repo_files;
use kiban_luau::sandbox::evaluate_plan;

use super::resolve_root;

pub(super) fn run_fix_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut root: Option<PathBuf> = None;
    let mut changed_only = false;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                if writeln!(out, "Usage: kiban fix [--dir <path>] [--changed]").is_err() {
                    return ExitCode::FAILURE;
                }
                return ExitCode::SUCCESS;
            }
            "--changed" => changed_only = true,
            "--dir" => {
                if let Some(val) = iter.next() {
                    root = Some(PathBuf::from(val));
                } else {
                    let _ = writeln!(err, "kiban fix: --dir requires a value");
                    return ExitCode::from(2);
                }
            }
            other => {
                let _ = writeln!(err, "kiban fix: unknown option '{other}'");
                return ExitCode::from(2);
            }
        }
    }

    let Some(repo_root) = resolve_root(root, "fix", err) else {
        return ExitCode::FAILURE;
    };
    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = match evaluate_plan(&repo_root, &pack_source) {
        Ok(plan) => plan,
        Err(plan_err) => {
            let _ = writeln!(err, "kiban fix: {plan_err}");
            return ExitCode::FAILURE;
        }
    };
    let scope = if changed_only {
        FileScope::Changed {
            base_branch: plan.repo.default_branch.clone(),
        }
    } else {
        FileScope::All
    };
    let discovered = match discover_files(&repo_root, &plan.repo.generated, &scope) {
        Ok(files) => files,
        Err(file_err) => {
            let _ = writeln!(err, "kiban fix: {file_err}");
            return ExitCode::FAILURE;
        }
    };
    let report = match format_repo_files(&repo_root, &plan, &discovered, TrustLevel::Trusted, None)
    {
        Ok(report) => report,
        Err(fix_err) => {
            let _ = writeln!(err, "kiban fix: {fix_err}");
            return ExitCode::FAILURE;
        }
    };
    for msg in &report.errors {
        let _ = writeln!(err, "kiban fix: {msg}");
    }
    if report.errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
