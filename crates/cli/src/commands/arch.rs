//! Handlers for `kiban arch`, `kiban arch dsm`, and shared `kiban check`
//! architecture integration.

mod git_diff;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::Result;
use kiban_arch::{
    ArchConfig, ArchitectureReport, AuditArtifactContext, AuditDiffContext, CO_CHANGE_RULE_ID,
    DsmMatrix, DsmOptions, EvidencePolicy, MIGRATION_HEURISTIC_RULE_ID, MIGRATION_RULE_ID,
    ModuleGraph, SHALLOW_HISTORY_RULE_ID, StubEdgeCache, build_dsm, render_dsm_ascii,
    render_dsm_html, run_architecture_audit_with_artifacts,
};
use kiban_core::{
    diagnostic::{Diagnostic, Span, sort_diagnostics},
    plan::{
        ArtifactsCliOverrides, ArtifactsConfig, EvidenceStatus, HistoryCliOverrides, Plan, Severity,
    },
};
use kiban_engine::{
    artifacts::{ArtifactLoadOutcome, EvidenceRequirement, load_index_artifacts},
    checks::{Selector, rule_selected},
    engine::CheckReport,
    files::{FileScope, discover_files},
};
use kiban_index::{ArtifactOverlay, FileIndexEntry};
use kiban_lsp_client::ExecutionSurface;
use serde::Serialize;

use self::git_diff::{
    build_git_ref_graph, collect_changed_paths, read_git_diff, resolve_merge_base,
};
use crate::{
    cli::{ArchArgs, ArchDsmArgs, ArchSubcommand, CliOutput, resolve_root, usage_error},
    commands::{
        index_cache::{load_or_refresh_index, load_plan_or_default},
        lsp_bridge::{enrich_arch_report, open_cli_bridge},
    },
};

/// Output format for `kiban arch dsm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DsmFormat {
    /// Structured JSON matrix.
    Json,
    /// Deterministic ASCII grid.
    Ascii,
    /// Self-contained offline HTML table.
    Html,
}

/// Output returned by `kiban arch`.
#[derive(Debug, Serialize)]
pub struct ArchOutcome {
    /// Full architecture audit report.
    pub report: ArchitectureReport,
    /// True when `--explain` requested detailed confidence and health output.
    #[serde(skip_serializing)]
    pub explain: bool,
}

/// Output returned by `kiban arch dsm`.
#[derive(Debug, Serialize)]
pub struct DsmOutcome {
    /// Rendered matrix structure.
    pub matrix: DsmMatrix,
    /// Requested output format.
    pub format: DsmFormat,
    /// Pre-rendered text payload for ASCII or HTML formats.
    #[serde(skip_serializing)]
    pub rendered_text: String,
}

pub(crate) fn run_arch_cmd(args: ArchArgs) -> Result<CliOutput> {
    if let Some(ArchSubcommand::Dsm(dsm_args)) = args.subcommand {
        return run_arch_dsm_cmd(dsm_args, args.dir);
    }

    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root)?;
    let arch_cfg = ArchConfig::from_plan(&plan)?;
    let cli_overrides = (!args.artifacts.is_empty())
        .then(|| {
            args.artifacts
                .into_overrides()
                .map_err(|err| usage_error(err.to_string()))
        })
        .transpose()?;
    let artifacts_cfg = resolve_artifacts_config(&plan, cli_overrides.as_ref())?;
    let artifact_load = load_arch_artifacts(&repo_root, &artifacts_cfg)?;
    let entries = load_entries_with_overlay(&repo_root, &plan, artifact_load.as_ref())?;
    let md_paths = discover_markdown_files(&repo_root, &plan)?;
    let mut cache = StubEdgeCache::default();

    let diff_ref = args.baseline_from_ref.as_deref().or_else(|| {
        args.changed
            .then(|| plan.repo.default_branch.as_deref().unwrap_or("main"))
    });
    let diff_inputs = load_diff_inputs(&repo_root, diff_ref);
    let diff_ctx = diff_inputs.as_context();
    let owned_artifact_ctx = build_artifact_context(artifact_load.as_ref(), &artifacts_cfg);
    let artifact_ctx = owned_artifact_ctx.as_context();

    let policy = if args.require_evidence {
        EvidencePolicy::RequireStrict
    } else {
        EvidencePolicy::FromConfig
    };
    let mut report = run_architecture_audit_with_artifacts(
        &repo_root,
        &entries,
        &md_paths,
        &arch_cfg,
        &mut cache,
        &diff_ctx,
        &artifact_ctx,
        policy,
    )?;
    if let Some(loaded) = artifact_load {
        report.diagnostics.extend(loaded.diagnostics);
        sort_diagnostics(&mut report.diagnostics);
    }
    let mut bridge = open_cli_bridge(&repo_root, &plan, ExecutionSurface::CliCheck, args.lsp)?;
    enrich_arch_report(&repo_root, &mut bridge, &mut report, &entries);

    Ok(CliOutput::Arch(Box::new(ArchOutcome {
        report,
        explain: args.explain,
    })))
}

fn run_arch_dsm_cmd(dsm_args: ArchDsmArgs, parent_dir: Option<PathBuf>) -> Result<CliOutput> {
    let repo_root = resolve_root(dsm_args.dir.or(parent_dir))?;
    let plan = load_plan_or_default(&repo_root)?;
    let (index, _) = load_or_refresh_index(&repo_root, &plan)?;
    let entries: Vec<_> = index.entries().cloned().collect();
    let mut cache = StubEdgeCache::default();
    let graph = ModuleGraph::build(&repo_root, &entries, &mut cache);
    let mut opts = DsmOptions {
        depth: dsm_args.depth,
        ..DsmOptions::default()
    };
    if let Some(focus) = dsm_args.focus {
        opts.focus = Some(focus);
    }
    if dsm_args.cycles_only {
        opts.cycles_only = true;
    }
    let matrix = build_dsm(&graph, &opts);
    let format = match dsm_args.render.as_str() {
        "json" => DsmFormat::Json,
        "ascii" => DsmFormat::Ascii,
        "html" => DsmFormat::Html,
        other => {
            return Err(usage_error(format!(
                "invalid --render {other:?} (expected json, ascii, or html)"
            )));
        }
    };
    let rendered_text = match format {
        DsmFormat::Json => serde_json::to_string_pretty(&matrix)?,
        DsmFormat::Ascii => render_dsm_ascii(&matrix),
        DsmFormat::Html => render_dsm_html(&matrix),
    };
    Ok(CliOutput::Dsm(Box::new(DsmOutcome {
        matrix,
        format,
        rendered_text,
    })))
}

fn resolve_artifacts_config(
    plan: &Plan,
    cli_overrides: Option<&ArtifactsCliOverrides>,
) -> Result<ArtifactsConfig> {
    let mut artifacts_cfg = plan.resolve_artifacts()?;
    if let Some(ov) = cli_overrides {
        artifacts_cfg = artifacts_cfg.with_cli_overrides(ov.clone());
    }
    Ok(artifacts_cfg)
}

fn load_arch_artifacts(
    repo_root: &Path,
    artifacts_cfg: &ArtifactsConfig,
) -> Result<Option<ArtifactLoadOutcome>> {
    if artifacts_cfg.scip.is_empty() && artifacts_cfg.lookup_tables.is_empty() {
        return Ok(None);
    }
    Ok(Some(load_index_artifacts(
        repo_root,
        artifacts_cfg,
        EvidenceRequirement::FromPolicy,
    )?))
}

fn load_entries_with_overlay(
    repo_root: &Path,
    plan: &Plan,
    artifact_load: Option<&ArtifactLoadOutcome>,
) -> Result<Vec<FileIndexEntry>> {
    let (mut index, _) = load_or_refresh_index(repo_root, plan)?;
    if let Some(loaded) = artifact_load {
        index.merge_artifact_overlay(loaded.overlay.clone());
    }
    Ok(index.entries().cloned().collect())
}

struct OwnedDiffInputs {
    resolved_base: Option<String>,
    baseline_graph: Option<ModuleGraph>,
    unified_diff: Option<String>,
    changed_paths: Option<Vec<String>>,
}

impl OwnedDiffInputs {
    fn as_context(&self) -> AuditDiffContext<'_> {
        AuditDiffContext {
            baseline_graph: self.baseline_graph.as_ref(),
            unified_diff: self.unified_diff.as_deref(),
            changed_paths: self.changed_paths.as_deref(),
            base_ref: self.resolved_base.as_deref(),
        }
    }
}

fn load_diff_inputs(repo_root: &Path, diff_ref: Option<&str>) -> OwnedDiffInputs {
    let resolved_base = diff_ref.and_then(|git_ref| resolve_merge_base(repo_root, git_ref));
    let baseline_graph = resolved_base
        .as_deref()
        .and_then(|base| build_git_ref_graph(repo_root, base));
    let unified_diff = resolved_base
        .as_deref()
        .and_then(|base| read_git_diff(repo_root, base));
    let changed_paths = diff_ref.map(|git_ref| {
        let base = resolved_base.as_deref().unwrap_or(git_ref);
        collect_changed_paths(repo_root, base)
    });
    OwnedDiffInputs {
        resolved_base,
        baseline_graph,
        unified_diff,
        changed_paths,
    }
}

struct OwnedArtifactContext<'a> {
    overlay: Option<&'a ArtifactOverlay>,
    stale_artifacts: Vec<String>,
    missing_artifacts: Vec<String>,
}

impl OwnedArtifactContext<'_> {
    fn as_context(&self) -> AuditArtifactContext<'_> {
        AuditArtifactContext {
            overlay: self.overlay,
            stale_artifacts: &self.stale_artifacts,
            missing_artifacts: &self.missing_artifacts,
        }
    }
}

fn build_artifact_context<'a>(
    artifact_load: Option<&'a ArtifactLoadOutcome>,
    artifacts_cfg: &ArtifactsConfig,
) -> OwnedArtifactContext<'a> {
    let Some(loaded) = artifact_load else {
        return OwnedArtifactContext {
            overlay: None,
            stale_artifacts: Vec::new(),
            missing_artifacts: Vec::new(),
        };
    };
    let index_patterns: BTreeSet<&str> = artifacts_cfg
        .scip
        .iter()
        .chain(artifacts_cfg.lookup_tables.iter())
        .map(String::as_str)
        .collect();
    let missing_artifacts = loaded
        .summary
        .missing_artifacts
        .iter()
        .filter(|path| index_patterns.contains(path.as_str()))
        .cloned()
        .collect();
    OwnedArtifactContext {
        overlay: Some(&loaded.overlay),
        stale_artifacts: loaded.summary.stale_artifacts.clone(),
        missing_artifacts,
    }
}

/// Optional Git ref diff target passed from `kiban check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckDiffTarget<'a> {
    None,
    GitRef(&'a str),
}

/// Options forwarded from `kiban check` into [`run_arch_for_check`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct ArchCheckOptions<'a> {
    pub(crate) diff_target: CheckDiffTarget<'a>,
    pub(crate) history: HistoryCliOverrides,
    pub(crate) artifacts_override: Option<&'a ArtifactsCliOverrides>,
    pub(crate) preloaded_artifacts: Option<&'a ArtifactLoadOutcome>,
    pub(crate) evidence_policy: EvidencePolicy,
}

const ARCH_CHECK_RULE_IDS: &[&str] = &[
    "arch/layer",
    "arch/forbidden",
    "arch/independence",
    "arch/protected",
    "arch/cycle",
    "arch/containment",
    "arch/evidence",
    "arch/drift/outlier-call",
    "arch/drift/axis-coverage",
    "arch/drift/sibling-omission",
    "arch/drift/paired-writes",
    "arch/drift/cache-symmetry",
    "arch/drift/impl-symmetry",
    "arch/drift/error-cleanup",
    "arch/reachability/unused",
    "arch/reachability/used-only-by-tests",
    "arch/reachability/orphaned-module",
    CO_CHANGE_RULE_ID,
    SHALLOW_HISTORY_RULE_ID,
    MIGRATION_RULE_ID,
    MIGRATION_HEURISTIC_RULE_ID,
    "docs/line-anchor",
];

fn wants_arch_check(plan: &Plan, selectors: &[Selector]) -> bool {
    selectors.is_empty()
        || ARCH_CHECK_RULE_IDS
            .iter()
            .any(|id| rule_selected(plan, selectors, id))
}

/// Runs `kiban-arch` checks inside `kiban check` when config, flags, or diff
/// mode enable them.
pub(crate) fn run_arch_for_check(
    repo_root: &Path,
    plan: &Plan,
    selectors: &[Selector],
    opts: &ArchCheckOptions<'_>,
    report: &mut CheckReport,
) -> Result<()> {
    let has_explicit_arch_cfg = plan.overrides.contains_key("architecture")
        || plan.overrides.contains_key("containment")
        || plan.overrides.contains_key("docs/line-anchor")
        || plan.overrides.contains_key("intent_drift")
        || plan.overrides.contains_key("reachability")
        || plan.overrides.contains_key("health");
    let has_history_cfg = plan.overrides.contains_key("history") || opts.history.enables_any();
    let diff_ref = match opts.diff_target {
        CheckDiffTarget::None => None,
        CheckDiffTarget::GitRef(r) => Some(r),
    };
    let has_diff_ref = diff_ref.is_some();
    let Some(md_paths) = wants_arch_check(plan, selectors)
        .then(|| discover_markdown_files(repo_root, plan))
        .transpose()?
        .filter(|paths| {
            has_explicit_arch_cfg || has_history_cfg || has_diff_ref || !paths.is_empty()
        })
    else {
        return Ok(());
    };

    let mut arch_cfg = ArchConfig::from_plan(plan)?;
    arch_cfg.history.apply_cli_overrides(opts.history)?;
    if !has_explicit_arch_cfg {
        // Keep unconfigured repos noise-free for cycles unless explicitly
        // enabled; still run observed boundaries, diff guards, history guards,
        // and #L line-anchor checks.
        arch_cfg.detect_cycles = false;
        arch_cfg.cargo_features.severity = Severity::Off;
        if arch_cfg.history.is_active() && !has_diff_ref && md_paths.is_empty() {
            arch_cfg.drift.enabled = false;
            arch_cfg.reachability.enabled = false;
        }
    }

    let needs_entries =
        has_explicit_arch_cfg || has_diff_ref || arch_cfg.history.migrations.enabled;
    let artifacts_cfg = resolve_artifacts_config(plan, opts.artifacts_override)?;
    let has_index_artifacts =
        !artifacts_cfg.scip.is_empty() || !artifacts_cfg.lookup_tables.is_empty();
    let use_artifacts = needs_entries && has_index_artifacts;
    let loaded_here = if use_artifacts && opts.preloaded_artifacts.is_none() {
        load_arch_artifacts(repo_root, &artifacts_cfg)?
    } else {
        None
    };
    let artifact_load = if use_artifacts {
        opts.preloaded_artifacts.or(loaded_here.as_ref())
    } else {
        None
    };

    let entries = if needs_entries {
        load_entries_with_overlay(repo_root, plan, artifact_load)?
    } else {
        Vec::new()
    };

    let mut cache = StubEdgeCache::default();
    let diff_inputs = load_diff_inputs(repo_root, diff_ref);
    let diff_ctx = diff_inputs.as_context();
    let owned_artifact_ctx = build_artifact_context(artifact_load, &artifacts_cfg);
    let artifact_ctx = owned_artifact_ctx.as_context();

    let arch_report = run_architecture_audit_with_artifacts(
        repo_root,
        &entries,
        &md_paths,
        &arch_cfg,
        &mut cache,
        &diff_ctx,
        &artifact_ctx,
        opts.evidence_policy,
    )?;

    if arch_report.evidence_failed && rule_selected(plan, selectors, "arch/evidence") {
        report
            .diagnostics
            .push(build_evidence_diagnostic(&arch_report));
    }

    for diag in arch_report.diagnostics {
        if rule_selected(plan, selectors, &diag.rule_id) {
            report.diagnostics.push(diag);
        }
    }
    sort_diagnostics(&mut report.diagnostics);
    Ok(())
}

fn build_evidence_diagnostic(arch_report: &ArchitectureReport) -> Diagnostic {
    let parse_errors = arch_report.evidence.parse_errors.len();
    let dynamic_imports = arch_report.evidence.unresolved_dynamic_imports.len();
    let has_static_gaps = parse_errors > 0 || dynamic_imports > 0;
    let has_history_gap = arch_report.history.evidence_status == EvidenceStatus::DegradedHistory;
    let detail = match (has_static_gaps, has_history_gap) {
        (true, true) => format!(
            "{parse_errors} parse errors, {dynamic_imports} unresolved dynamic imports, and degraded git history ({} commit(s) observed, shallow={})",
            arch_report.history.observed_commits, arch_report.history.is_shallow
        ),
        (false, true) => format!(
            "coverage gap: degraded git history ({} commit(s) observed, shallow={})",
            arch_report.history.observed_commits, arch_report.history.is_shallow
        ),
        (_, false) => {
            format!("{parse_errors} parse errors, {dynamic_imports} unresolved dynamic imports")
        }
    };
    Diagnostic {
        rule_id: "arch/evidence".to_owned(),
        severity: Severity::Error,
        path: ".kiban/init.luau".to_owned(),
        span: Span {
            byte_start: 0,
            byte_end: 0,
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
        },
        message: format!("architecture evidence incomplete ({detail})"),
        note: Some(
            "fix syntax errors, fetch full git history, or disable --require-evidence".to_owned(),
        ),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}

fn discover_markdown_files(repo_root: &Path, plan: &Plan) -> Result<Vec<String>> {
    let files = discover_files(repo_root, &plan.repo.generated, &FileScope::All)?;
    let mut out = Vec::new();
    for file in files {
        if Path::new(&file.display_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            out.push(file.display_path);
        }
    }
    out.sort();
    Ok(out)
}
