use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use kiban_core::pack::CompositePackSource;
use kiban_core::plan::PlanFilter;
use kiban_luau::sandbox::evaluate_plan;

use super::{current_host_os, resolve_root, write_pretty_json};

enum PlanOutput {
    Summary,
    Json,
    ToolsLines,
    ToolsJson,
}

struct PlanInvocation {
    root: Option<PathBuf>,
    filter: PlanFilter,
    output: PlanOutput,
}

enum ParsedPlan {
    Help,
    Run(PlanInvocation),
    UsageError(String),
}

pub(super) fn run_plan<I>(args: I, out: &mut impl Write, err: &mut impl Write) -> ExitCode
where
    I: IntoIterator<Item = String>,
{
    let invocation = match parse_plan_args(args) {
        ParsedPlan::Help => {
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
        ParsedPlan::UsageError(message) => {
            let _ = writeln!(err, "kiban plan: {message}");
            return ExitCode::from(2);
        }
        ParsedPlan::Run(inv) => inv,
    };

    let Some(repo_root) = resolve_root(invocation.root, "plan", err) else {
        return ExitCode::FAILURE;
    };

    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = match evaluate_plan(&repo_root, &pack_source) {
        Ok(plan) => plan,
        Err(plan_err) => {
            let _ = writeln!(err, "kiban plan: {plan_err}");
            return ExitCode::FAILURE;
        }
    };

    match invocation.output {
        PlanOutput::ToolsJson => match plan.required_tools(&invocation.filter) {
            Ok(tools) => write_pretty_json(&tools, "plan", out, err),
            Err(plan_err) => {
                let _ = writeln!(err, "kiban plan: {plan_err}");
                ExitCode::FAILURE
            }
        },
        PlanOutput::ToolsLines => match plan.required_tools(&invocation.filter) {
            Ok(tools) => {
                for tool in tools {
                    if writeln!(out, "{tool}").is_err() {
                        return ExitCode::FAILURE;
                    }
                }
                ExitCode::SUCCESS
            }
            Err(plan_err) => {
                let _ = writeln!(err, "kiban plan: {plan_err}");
                ExitCode::FAILURE
            }
        },
        PlanOutput::Json => write_pretty_json(&plan, "plan", out, err),
        PlanOutput::Summary => {
            if writeln!(
                out,
                "plan: {} sources, {} packs, {} rules, {} checks, {} tools ({} us)",
                plan.sources.len(),
                plan.packs.len(),
                plan.rules.len(),
                plan.checks.len(),
                plan.tools.len(),
                plan.elapsed_micros
            )
            .is_err()
            {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
    }
}

fn parse_plan_args<I>(args: I) -> ParsedPlan
where
    I: IntoIterator<Item = String>,
{
    let mut json_requested = false;
    let mut tools_requested = false;
    let mut root: Option<PathBuf> = None;
    let mut filter = PlanFilter {
        profile: None,
        component: None,
        overlay: None,
        host_os: current_host_os(),
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return ParsedPlan::Help,
            "--json" => json_requested = true,
            "--tools" => tools_requested = true,
            "--profile" => match iter.next() {
                Some(val) => filter.profile = Some(val),
                None => return ParsedPlan::UsageError("--profile requires a value".to_owned()),
            },
            "--component" => match iter.next() {
                Some(val) => filter.component = Some(val),
                None => return ParsedPlan::UsageError("--component requires a value".to_owned()),
            },
            "--overlay" => match iter.next() {
                Some(val) => filter.overlay = Some(val),
                None => return ParsedPlan::UsageError("--overlay requires a value".to_owned()),
            },
            "--dir" => match iter.next() {
                Some(val) => root = Some(PathBuf::from(val)),
                None => return ParsedPlan::UsageError("--dir requires a value".to_owned()),
            },
            other => return ParsedPlan::UsageError(format!("unknown option '{other}'")),
        }
    }

    let output = match (tools_requested, json_requested) {
        (true, true) => PlanOutput::ToolsJson,
        (true, false) => PlanOutput::ToolsLines,
        (false, true) => PlanOutput::Json,
        (false, false) => PlanOutput::Summary,
    };
    ParsedPlan::Run(PlanInvocation {
        root,
        filter,
        output,
    })
}
