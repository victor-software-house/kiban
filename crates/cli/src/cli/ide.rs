use anyhow::Result;
use kiban_core::pack::CompositePackSource;
use kiban_engine::ide::{IdeSetupOptions, run_ide_setup};

use super::args::{IdeArgs, IdeCommand};
use super::hooks::load_optional_plan;
use super::output::CliOutput;
use super::resolve_root;

pub(super) fn run_ide_cmd(args: IdeArgs) -> Result<CliOutput> {
    match args.command {
        IdeCommand::Setup(setup_args) => {
            let repo_root = resolve_root(setup_args.dir)?;
            let pack_source = CompositePackSource::for_repo(&repo_root);
            let plan = load_optional_plan(&repo_root, &pack_source)?;
            let report =
                run_ide_setup(&repo_root, &plan, &pack_source, &IdeSetupOptions::default())?;
            Ok(CliOutput::IdeSetup(report))
        }
    }
}
