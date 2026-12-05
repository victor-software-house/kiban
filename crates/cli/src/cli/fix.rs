use std::io::{self, Write as _};

use anyhow::Result;
use kiban_core::pack::CompositePackSource;
use kiban_core::trust::TrustLevel;
use kiban_engine::files::{FileScope, discover_files};
use kiban_engine::fix::format_repo_files;
use kiban_luau::sandbox::evaluate_plan;

use super::args::FixArgs;
use super::output::{CliOutput, FixOutcome};
use super::resolve_root;

pub(super) fn run_fix_cmd(args: FixArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = evaluate_plan(&repo_root, &pack_source)?;
    let scope = if args.changed {
        FileScope::Changed {
            base_branch: plan.repo.default_branch.clone(),
        }
    } else {
        FileScope::All
    };
    let discovered = discover_files(&repo_root, &plan.repo.generated, &scope)?;
    let report = format_repo_files(&repo_root, &plan, &discovered, TrustLevel::Trusted, None)?;
    for msg in &report.errors {
        let _ = writeln!(io::stderr().lock(), "kiban fix: {msg}");
    }
    Ok(CliOutput::Fix(FixOutcome {
        files_modified: report.files_modified,
        errors: report.errors,
    }))
}
