use anyhow::Result;

use super::args::LspArgs;
use super::output::{CliOutput, EmptyOutcome};
use crate::lsp::{LspOptions, run_stdio};

pub(super) fn run_lsp_cmd(args: LspArgs) -> Result<CliOutput> {
    let options = LspOptions {
        root_override: args.dir,
        trust_file: None,
        cfg_cache_dir: None,
    };
    run_stdio(&options)?;
    Ok(CliOutput::Empty(EmptyOutcome::default()))
}
