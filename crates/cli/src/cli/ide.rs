use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use kiban_core::pack::CompositePackSource;
use kiban_engine::ide::{IdeSetupOptions, run_ide_setup};

use super::hooks::load_optional_plan;
use super::{resolve_root, write_pretty_json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdeFormat {
    Text,
    Json,
}

pub(super) fn run_ide_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    match iter.next().as_deref() {
        None | Some("-h" | "--help") => {
            if writeln!(out, "Usage: kiban ide setup [--dir <path>] [--json]").is_err() {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some("setup") => run_ide_setup_cmd(iter, out, err),
        Some(other) => {
            let _ = writeln!(err, "kiban ide: unknown subcommand '{other}'");
            ExitCode::from(2)
        }
    }
}

fn run_ide_setup_cmd<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut root: Option<PathBuf> = None;
    let mut format = IdeFormat::Text;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                if writeln!(out, "Usage: kiban ide setup [--dir <path>] [--json]").is_err() {
                    return ExitCode::FAILURE;
                }
                return ExitCode::SUCCESS;
            }
            "--json" => format = IdeFormat::Json,
            "--dir" => {
                if let Some(val) = iter.next() {
                    root = Some(PathBuf::from(val));
                } else {
                    let _ = writeln!(err, "kiban ide setup: --dir requires a value");
                    return ExitCode::from(2);
                }
            }
            other => {
                let _ = writeln!(err, "kiban ide setup: unknown option '{other}'");
                return ExitCode::from(2);
            }
        }
    }

    let Some(repo_root) = resolve_root(root, "ide setup", err) else {
        return ExitCode::FAILURE;
    };
    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = match load_optional_plan(&repo_root, &pack_source) {
        Ok(plan) => plan,
        Err(plan_err) => {
            let _ = writeln!(err, "kiban ide setup: {plan_err}");
            return ExitCode::FAILURE;
        }
    };
    let options = IdeSetupOptions::default();
    let report = match run_ide_setup(&repo_root, &plan, &pack_source, &options) {
        Ok(report) => report,
        Err(setup_err) => {
            let _ = writeln!(err, "kiban ide setup: {setup_err}");
            return ExitCode::FAILURE;
        }
    };

    if format == IdeFormat::Json {
        return write_pretty_json(&report, "ide setup", out, err);
    }

    if writeln!(out, "luau types: {}", report.types_path.display()).is_err()
        || writeln!(out, "baseline schema: {}", report.schema_path.display()).is_err()
        || writeln!(out, "tombi config: {}", report.tombi_config_path.display()).is_err()
    {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
