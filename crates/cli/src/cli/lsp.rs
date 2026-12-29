use anyhow::Result;

use super::{
    args::LspArgs,
    output::{CliOutput, EmptyOutcome},
};
use crate::lsp::{LspOptions, run_stdio};

pub(super) fn run_lsp_cmd(args: LspArgs) -> Result<CliOutput> {
    let nested_ignore = args.nested_ignore.resolve_override()?;
    let task_queue = args.task_queue.resolve_override()?;
    let grammars = args.grammars.resolve_override()?;
    let options = LspOptions {
        root_override: args.dir,
        trust_file: None,
        cfg_cache_dir: None,
        flags: args.flags,
        nested_ignore,
        task_queue,
        grammars,
    };
    run_stdio(&options)?;
    Ok(CliOutput::Empty(EmptyOutcome::default()))
}
