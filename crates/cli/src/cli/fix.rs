use std::io::{self, Write as _};

use anyhow::Result;
use kiban_core::pack::CompositePackSource;
use kiban_core::plan::DEFAULT_FIX_MIN_CONFIDENCE;
use kiban_core::trust::TrustLevel;
use kiban_engine::engine::{CheckOptions, run_check};
use kiban_engine::files::{FileScope, discover_files};
use kiban_engine::fix::{build_edit_plan_from_diagnostics, format_repo_files};
use kiban_luau::sandbox::evaluate_plan;

use super::args::FixArgs;
use super::output::{CliOutput, FixOutcome};
use super::{resolve_root, usage_error};

pub(super) fn run_fix_cmd(args: FixArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let min_confidence = args.min_confidence.unwrap_or(DEFAULT_FIX_MIN_CONFIDENCE);
    if !min_confidence.is_finite() || !(0.0..=1.0).contains(&min_confidence) {
        return Err(usage_error(format!(
            "--min-confidence must be between 0.0 and 1.0, got {min_confidence}"
        )));
    }

    let pack_source = CompositePackSource::for_repo(&repo_root);
    let plan = evaluate_plan(&repo_root, &pack_source)?;
    let scope = if args.changed {
        FileScope::Changed {
            base_branch: plan.repo.default_branch.clone(),
        }
    } else {
        FileScope::All
    };

    let check = run_check(
        &repo_root,
        &plan,
        &CheckOptions {
            scope: scope.clone(),
            ..CheckOptions::default()
        },
    )?;
    let edit_plan = build_edit_plan_from_diagnostics(&repo_root, &check.diagnostics)?;
    if args.dry_run {
        return Ok(CliOutput::EditPlan(Box::new(edit_plan)));
    }

    let mut files_modified = 0usize;
    if !edit_plan.files.is_empty() {
        let applied = edit_plan.apply_atomic(&repo_root, min_confidence)?;
        files_modified += applied.files_modified;
    }

    let discovered = discover_files(&repo_root, &plan.repo.generated, &scope)?;
    let report = format_repo_files(&repo_root, &plan, &discovered, TrustLevel::Trusted, None)?;
    for msg in &report.errors {
        let _ = writeln!(io::stderr().lock(), "kiban fix: {msg}");
    }
    Ok(CliOutput::Fix(FixOutcome {
        files_modified: files_modified + report.files_modified,
        errors: report.errors,
    }))
}
