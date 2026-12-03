//! Command-line argument parsing and subcommand dispatch.

use std::env;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::loader::BuiltinPackSource;
use crate::plan::{PlanFilter, TargetOs};
use crate::sandbox::evaluate_plan;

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
        Some(other) => {
            let _ = writeln!(err, "kiban: unknown command '{other}'");
            ExitCode::from(2)
        }
    }
}

fn run_plan<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let mut json_mode = false;
    let mut tools_mode = false;
    let mut root: Option<PathBuf> = None;
    let mut filter = PlanFilter {
        host_os: current_host_os(),
        ..PlanFilter::default()
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                if writeln!(
                    out,
                    "Usage: kiban plan [--json] [--tools] [--profile <name>] [--component <name>] [--overlay <name>] [--dir <path>]"
                )
                .is_err()
                {
                    return ExitCode::FAILURE;
                }
                return ExitCode::SUCCESS;
            }
            "--json" => json_mode = true,
            "--tools" => tools_mode = true,
            "--profile" => {
                let Some(val) = iter.next() else {
                    let _ = writeln!(err, "kiban plan: --profile requires a value");
                    return ExitCode::from(2);
                };
                filter.profile = Some(val);
            }
            "--component" => {
                let Some(val) = iter.next() else {
                    let _ = writeln!(err, "kiban plan: --component requires a value");
                    return ExitCode::from(2);
                };
                filter.component = Some(val);
            }
            "--overlay" => {
                let Some(val) = iter.next() else {
                    let _ = writeln!(err, "kiban plan: --overlay requires a value");
                    return ExitCode::from(2);
                };
                filter.overlay = Some(val);
            }
            "--dir" => {
                let Some(val) = iter.next() else {
                    let _ = writeln!(err, "kiban plan: --dir requires a value");
                    return ExitCode::from(2);
                };
                root = Some(PathBuf::from(val));
            }
            other => {
                let _ = writeln!(err, "kiban plan: unknown option '{other}'");
                return ExitCode::from(2);
            }
        }
    }

    let repo_root = match root {
        Some(path) => path,
        None => match env::current_dir() {
            Ok(dir) => dir,
            Err(io_err) => {
                let _ = writeln!(err, "kiban plan: cannot read current directory: {io_err}");
                return ExitCode::FAILURE;
            }
        },
    };

    let plan = match evaluate_plan(&repo_root, &BuiltinPackSource) {
        Ok(plan) => plan,
        Err(plan_err) => {
            let _ = writeln!(err, "kiban plan: {plan_err}");
            return ExitCode::FAILURE;
        }
    };

    if tools_mode {
        let tools = match plan.required_tools(&filter) {
            Ok(tools) => tools,
            Err(plan_err) => {
                let _ = writeln!(err, "kiban plan: {plan_err}");
                return ExitCode::FAILURE;
            }
        };
        if json_mode {
            match serde_json::to_string_pretty(&tools) {
                Ok(rendered) => {
                    if writeln!(out, "{rendered}").is_err() {
                        return ExitCode::FAILURE;
                    }
                }
                Err(ser_err) => {
                    let _ = writeln!(err, "kiban plan: {ser_err}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            for tool in tools {
                if writeln!(out, "{tool}").is_err() {
                    return ExitCode::FAILURE;
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    if json_mode {
        match serde_json::to_string_pretty(&plan) {
            Ok(rendered) => {
                if writeln!(out, "{rendered}").is_err() {
                    return ExitCode::FAILURE;
                }
            }
            Err(ser_err) => {
                let _ = writeln!(err, "kiban plan: {ser_err}");
                return ExitCode::FAILURE;
            }
        }
    } else if writeln!(
        out,
        "plan: {} sources, {} packs, {} rules, {} checks, {} tools ({} us)",
        plan.sources.len(),
        plan.packs.len(),
        plan.rules.len(),
        plan.checks.len(),
        plan.tools.len(),
        plan.plan_micros
    )
    .is_err()
    {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

const fn current_host_os() -> Option<TargetOs> {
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
        "  plan       Evaluate Phase 1 config and print the plan or required tools"
    )?;
    writeln!(out, "  --version  Print the kiban version")
}
