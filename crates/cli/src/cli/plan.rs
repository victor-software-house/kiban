use anyhow::Result;
use kiban_core::{pack::CompositePackSource, plan::PlanFilter};
use kiban_luau::sandbox::evaluate_plan;

use super::{args::PlanArgs, current_host_os, output::CliOutput, resolve_root};

pub(super) fn run_plan_cmd(args: PlanArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = evaluate_plan(&repo_root, &pack_source)?;

    if args.tools {
        let mut filter = PlanFilter {
            host_os: current_host_os(),
            ..PlanFilter::default()
        };
        if let Some(profile) = args.profile {
            filter.profile = Some(profile);
        }
        if let Some(component) = args.component {
            filter.component = Some(component);
        }
        if let Some(overlay) = args.overlay {
            filter.overlay = Some(overlay);
        }
        let tools = plan.required_tools(&filter)?;
        Ok(CliOutput::PlanTools(tools))
    } else {
        Ok(CliOutput::Plan(Box::new(plan)))
    }
}
