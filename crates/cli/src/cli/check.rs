use std::{
    collections::BTreeSet,
    env,
    io::{self, Write as _},
    path::Path,
};

use anyhow::Result;
use ctl_core::format::FormatName;
use kiban_arch::EvidencePolicy;
use kiban_core::{
    cache::{CacheMode, RemoteCacheConfig, RemoteCacheWrite},
    diagnostic::{OutputFormat, sort_diagnostics},
    error::KibanError,
    pack::{CompositePackSource, PackSource},
    plan::{
        ArtifactsCliOverrides, AuditLevel, DEFAULT_FIX_MIN_CONFIDENCE, GrammarsCliOverrides,
        HistoryCliOverrides, NestedIgnoreOverride, Plan, ResolvedTaskRow, TargetOs,
        TaskQueueOverride,
    },
};
use kiban_engine::{
    checks::{Selector, rule_selected},
    engine::{CheckOptions, CheckReport, run_check},
    files::FileScope,
    fix::{apply_fixes, build_edit_plan_from_diagnostics},
    ignore_eval::discover_and_filter_files,
    suppressions::RatchetMode,
};
use kiban_luau::{
    sandbox::evaluate_plan,
    worker::{
        LuauCheckRequest, Phase2Budget, TaskResolverRequest, run_luau_checks,
        run_task_queue_resolvers,
    },
};

use super::{
    args::CheckArgs,
    current_host_os,
    hooks::load_optional_plan,
    output::{CheckOutcome, CliOutput},
    resolve_root, usage_error,
};
use crate::commands::{ArchCheckOptions, CheckDiffTarget, enrich_check_report, run_arch_for_check};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixPassStatus {
    Clean,
    FileErrors,
}

fn parse_audit_level_arg(raw: Option<&str>) -> Result<Option<AuditLevel>> {
    raw.map(|value| AuditLevel::parse(value).map_err(|err| usage_error(err.to_string())))
        .transpose()
}

fn resolve_artifacts_override(args: &CheckArgs) -> Result<Option<ArtifactsCliOverrides>> {
    (!args.artifacts.is_empty())
        .then(|| {
            args.artifacts
                .clone()
                .into_overrides()
                .map_err(|err| usage_error(err.to_string()))
        })
        .transpose()
}

pub(super) fn run_check_cmd(
    args: &CheckArgs,
    explicit_format: Option<FormatName>,
) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir.clone())?;
    let selectors: Vec<Selector> = args
        .selectors
        .iter()
        .map(|raw| Selector::parse(raw))
        .collect();
    let config_req = if args.artifacts.is_empty() {
        ConfigRequirement::Required
    } else {
        ConfigRequirement::Optional
    };
    let artifacts_override = resolve_artifacts_override(args)?;

    let import_override = args
        .imports
        .to_cli_override()
        .map_err(|err| usage_error(err.to_string()))?;

    let pack_source = CompositePackSource::for_repo(&repo_root);
    let mut plan = load_check_plan(&repo_root, &selectors, config_req, &pack_source)?;
    plan.apply_organize_imports_cli_override(import_override);

    let fallback_format = resolve_fallback_format(&plan, args.profile.as_deref(), explicit_format)?;

    let scope = if args.changed {
        FileScope::Changed {
            base_branch: plan.repo.default_branch.clone(),
        }
    } else {
        FileScope::All
    };

    let nested_ignore = args.nested_ignore.resolve_override()?;
    let task_queue = args.task_queue.resolve_override()?;
    let extra_task_rows = resolve_cli_task_rows(&repo_root, &plan, &pack_source, &task_queue)?;
    let grammars = args.grammars.resolve_override()?;
    if args.history.co_change_window == Some(0) {
        return Err(usage_error("--co-change-window must be an integer >= 1"));
    }
    let options = build_check_options(
        args,
        CheckRuntimeInputs {
            scope: scope.clone(),
            selectors: selectors.clone(),
            nested_ignore: nested_ignore.clone(),
            artifacts_override: artifacts_override.clone(),
            task_queue,
            extra_task_rows,
            grammars,
        },
    )?;

    let mut report = run_check(&repo_root, &plan, &options)?;

    let mut fix_failed = false;
    if args.fix {
        let min_confidence = validate_min_confidence(args.min_confidence)?;
        if args.dry_run {
            let edit_plan = build_edit_plan_from_diagnostics(&repo_root, &report.diagnostics)?;
            return Ok(CliOutput::EditPlan(Box::new(edit_plan)));
        }
        if apply_fix_pass(&repo_root, &plan, &options, min_confidence, &mut report)?
            == FixPassStatus::FileErrors
        {
            fix_failed = true;
        }
    }

    let luau_selection = LuauCheckSelection {
        profile: args.profile.as_deref(),
        selectors: &selectors,
        scope: &scope,
        nested_ignore: &nested_ignore,
    };
    run_active_luau_checks(
        &repo_root,
        &plan,
        &pack_source,
        &luau_selection,
        &mut report,
    )?;

    let diff_target = resolve_diff_target(&options, &plan);
    let preloaded_artifacts = report.loaded_artifacts.take();
    let arch_opts = ArchCheckOptions {
        diff_target,
        history: HistoryCliOverrides::from(args.history),
        artifacts_override: artifacts_override.as_ref(),
        preloaded_artifacts: preloaded_artifacts.as_deref(),
        evidence_policy: if args.require_evidence {
            EvidencePolicy::RequireStrict
        } else {
            EvidencePolicy::FromConfig
        },
    };
    run_arch_for_check(&repo_root, &plan, &selectors, &arch_opts, &mut report)?;
    report.loaded_artifacts = preloaded_artifacts;
    enrich_check_report(&repo_root, &plan, args.lsp, &mut report)?;

    Ok(CliOutput::Check(CheckOutcome {
        report,
        fix_failed,
        fallback_format,
    }))
}

fn resolve_cli_task_rows(
    repo_root: &Path,
    plan: &Plan,
    pack_source: &dyn PackSource,
    task_override: &TaskQueueOverride,
) -> Result<Vec<ResolvedTaskRow>> {
    let mut effective = plan.task_queue.clone();
    effective.apply_cli_override(task_override)?;
    if !effective.is_enabled() || !effective.has_resolver {
        return Ok(Vec::new());
    }
    let sources = effective.effective_sources();
    let rows = run_task_queue_resolvers(&TaskResolverRequest {
        repo_root,
        plan,
        pack_source,
        sources: &sources,
        budget: Phase2Budget::default(),
    })?;
    Ok(rows)
}

struct CheckRuntimeInputs {
    scope: FileScope,
    selectors: Vec<Selector>,
    nested_ignore: NestedIgnoreOverride,
    artifacts_override: Option<ArtifactsCliOverrides>,
    task_queue: TaskQueueOverride,
    extra_task_rows: Vec<ResolvedTaskRow>,
    grammars: GrammarsCliOverrides,
}

fn build_check_options(args: &CheckArgs, inputs: CheckRuntimeInputs) -> Result<CheckOptions> {
    let cache_mode = if args.no_cache { CacheMode::Disabled } else { CacheMode::Enabled };
    let cache_write = if args.cache_write {
        RemoteCacheWrite::ReadWrite
    } else {
        RemoteCacheWrite::ReadOnly
    };
    let remote_cache = resolve_remote_cache_config(
        args.cache_url.clone(),
        args.cache_signing_key.clone(),
        cache_write,
    );
    let on_unused_ignore = parse_audit_level_arg(args.on_unused_ignore.as_deref())?;
    let on_missing_reason = parse_audit_level_arg(args.on_missing_reason.as_deref())?;
    let on_unused_disable = parse_audit_level_arg(args.on_unused_disable.as_deref())?;
    let ratchet_mode = match (args.suppress_all, args.prune_suppressions) {
        (true, _) => RatchetMode::SuppressAll,
        (false, true) => RatchetMode::Prune,
        (false, false) => RatchetMode::Check,
    };

    let options = CheckOptions::builder()
        .scope(inputs.scope)
        .cache_mode(cache_mode)
        .maybe_cache_file(args.cache_file.clone())
        .maybe_remote_cache(remote_cache)
        .selectors(inputs.selectors)
        .maybe_on_unused_ignore(on_unused_ignore)
        .maybe_on_missing_reason(on_missing_reason)
        .maybe_on_unused_disable(on_unused_disable)
        .nested_ignore(inputs.nested_ignore)
        .task_queue(inputs.task_queue)
        .extra_task_rows(inputs.extra_task_rows)
        .grammars(inputs.grammars)
        .ratchet_mode(ratchet_mode)
        .maybe_baseline_from_ref(args.baseline_from_ref.clone())
        .maybe_artifacts_override(inputs.artifacts_override);
    let options = if args.generated {
        options.include_generated()
    } else {
        options.without_include_generated()
    };
    let options = if args.timings { options.timings() } else { options.without_timings() };
    let options = if args.require_evidence {
        options.require_evidence()
    } else {
        options.without_require_evidence()
    };
    Ok(options.build())
}
fn resolve_diff_target<'a>(options: &'a CheckOptions, plan: &'a Plan) -> CheckDiffTarget<'a> {
    if let Some(git_ref) = options.baseline_from_ref.as_deref() {
        return CheckDiffTarget::GitRef(git_ref);
    }
    match &options.scope {
        FileScope::Changed { base_branch } => CheckDiffTarget::GitRef(
            base_branch
                .as_deref()
                .or(plan.repo.default_branch.as_deref())
                .unwrap_or("main"),
        ),
        FileScope::All => CheckDiffTarget::None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigRequirement {
    Required,
    Optional,
}

fn load_check_plan(
    repo_root: &Path,
    selectors: &[Selector],
    requirement: ConfigRequirement,
    pack_source: &dyn PackSource,
) -> Result<Plan, KibanError> {
    if selectors.is_empty() && requirement == ConfigRequirement::Required {
        evaluate_plan(repo_root, pack_source)
    } else {
        load_optional_plan(repo_root, pack_source)
    }
}

fn validate_min_confidence(raw: Option<f32>) -> Result<f32> {
    let val = raw.unwrap_or(DEFAULT_FIX_MIN_CONFIDENCE);
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(usage_error(format!(
            "--min-confidence must be between 0.0 and 1.0, got {val}"
        )));
    }
    Ok(val)
}

fn apply_fix_pass(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    min_confidence: f32,
    report: &mut CheckReport,
) -> Result<FixPassStatus> {
    let edit_plan = build_edit_plan_from_diagnostics(repo_root, &report.diagnostics)?;
    if edit_plan.confidence < min_confidence {
        let _ = writeln!(
            io::stderr().lock(),
            "kiban check: fixes skipped: confidence {:.2} below --min-confidence {:.2}",
            edit_plan.confidence,
            min_confidence
        );
        return Ok(FixPassStatus::Clean);
    }
    let fixed = apply_fixes(repo_root, &report.diagnostics)?;
    if fixed.files_skipped > 0 {
        let _ = writeln!(
            io::stderr().lock(),
            "kiban check: skipped {} fix target(s) outside repository root",
            fixed.files_skipped
        );
    }
    for file_err in &fixed.errors {
        let _ = writeln!(io::stderr().lock(), "kiban check: {file_err}");
    }
    if fixed.edits_applied > 0 {
        *report = run_check(repo_root, plan, options)?;
    }
    if fixed.errors.is_empty() {
        Ok(FixPassStatus::Clean)
    } else {
        Ok(FixPassStatus::FileErrors)
    }
}

struct LuauCheckSelection<'a> {
    profile: Option<&'a str>,
    selectors: &'a [Selector],
    scope: &'a FileScope,
    nested_ignore: &'a NestedIgnoreOverride,
}

fn run_active_luau_checks(
    repo_root: &Path,
    plan: &Plan,
    pack_source: &dyn PackSource,
    selection: &LuauCheckSelection<'_>,
    report: &mut CheckReport,
) -> Result<()> {
    let active_luau_checks = select_luau_checks(
        plan,
        selection.profile,
        selection.selectors,
        current_host_os(),
    );
    if active_luau_checks.is_empty() {
        return Ok(());
    }
    let mut ignore_cfg = plan.ignore.clone();
    ignore_cfg.apply_nested_override(selection.nested_ignore);
    let (filtered_files, _) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &ignore_cfg,
        selection.scope,
    )?;
    let repo_files = filtered_files
        .into_iter()
        .map(|file| file.display_path)
        .collect::<Vec<_>>();
    let luau_diags = run_luau_checks(&LuauCheckRequest {
        repo_root,
        plan,
        pack_source,
        check_ids: &active_luau_checks,
        repo_files: &repo_files,
        budget: Phase2Budget::default(),
    })?;
    report.diagnostics.extend(luau_diags);
    sort_diagnostics(&mut report.diagnostics);
    Ok(())
}

fn select_luau_checks(
    plan: &Plan,
    profile_name: Option<&str>,
    selectors: &[Selector],
    host_os: Option<TargetOs>,
) -> Vec<String> {
    let selected: Option<BTreeSet<&str>> = match profile_name {
        Some(name) => {
            let Some(spec) = plan.profiles.get(name).filter(|spec| {
                !matches!(
                    (spec.os, host_os),
                    (Some(profile_os), Some(current)) if profile_os != current
                )
            }) else {
                return Vec::new();
            };
            (!spec.run.iter().any(|entry| entry == "all"))
                .then(|| spec.run.iter().map(String::as_str).collect())
        }
        None => None,
    };

    plan.active_callback_checks(host_os)
        .filter(|check| {
            selected
                .as_ref()
                .is_none_or(|set| set.contains(check.id.as_str()))
        })
        .filter(|check| selectors.is_empty() || rule_selected(plan, selectors, &check.id))
        .map(|check| check.id.clone())
        .collect()
}

fn resolve_fallback_format(
    plan: &Plan,
    profile: Option<&str>,
    explicit_format: Option<FormatName>,
) -> Result<OutputFormat> {
    if explicit_format.is_some() {
        return Ok(OutputFormat::Terminal);
    }
    if let Some(name) = profile {
        let spec = plan
            .profiles
            .get(name)
            .ok_or_else(|| usage_error(format!("unknown profile {name:?}")))?;
        if let Some(raw) = &spec.format {
            return OutputFormat::parse(raw).map_err(|err| usage_error(err.to_string()));
        }
    }
    Ok(OutputFormat::Terminal)
}

fn resolve_remote_cache_config(
    flag_url: Option<String>,
    flag_signing_key: Option<String>,
    flag_write: RemoteCacheWrite,
) -> Option<RemoteCacheConfig> {
    let endpoint = flag_url
        .or_else(|| env::var("KIBAN_CACHE_URL").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let signing_key = flag_signing_key
        .or_else(|| env::var("KIBAN_CACHE_SIGNING_KEY").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let token = env::var("KIBAN_CACHE_TOKEN").ok().filter(|s| !s.is_empty());
    let env_write = env::var("KIBAN_CACHE_WRITE").is_ok_and(|val| {
        matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    });
    let write = if flag_write == RemoteCacheWrite::ReadWrite || env_write {
        RemoteCacheWrite::ReadWrite
    } else {
        RemoteCacheWrite::ReadOnly
    };
    let timeout_ms = env::var("KIBAN_CACHE_TIMEOUT_MS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(RemoteCacheConfig::DEFAULT_TIMEOUT_MS);

    Some(RemoteCacheConfig {
        endpoint,
        token,
        signing_key,
        write,
        timeout_ms,
    })
}
