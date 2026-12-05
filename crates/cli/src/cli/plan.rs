use anyhow::Result;
use kiban_core::pack::CompositePackSource;
use kiban_core::plan::PlanFilter;
use kiban_luau::sandbox::evaluate_plan;

use super::args::PlanArgs;
use super::output::CliOutput;
use super::{current_host_os, resolve_root};

pub(super) fn run_plan_cmd(args: PlanArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = evaluate_plan(&repo_root, &pack_source)?;

    if args.tools {
        let filter = PlanFilter {
            profile: args.profile,
            component: args.component,
            overlay: args.overlay,
            host_os: current_host_os(),
        };
        let tools = plan.required_tools(&filter)?;
        Ok(CliOutput::PlanTools(tools))
    } else {
        Ok(CliOutput::Plan(Box::new(plan)))
    }
}
