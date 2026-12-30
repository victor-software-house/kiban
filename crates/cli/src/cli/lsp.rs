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
    let options = LspOptions::builder()
        .maybe_root_override(args.dir)
        .flags(args.flags)
        .nested_ignore(nested_ignore)
        .task_queue(task_queue)
        .grammars(grammars)
        .build();
    run_stdio(&options)?;
    Ok(CliOutput::Empty(EmptyOutcome::default()))
}
