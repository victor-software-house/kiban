//! Handler for `kiban refactor extract-file`.
//! Runs `kiban-engine`, `kiban-arch`, and optional `kiban-lsp-client` checks.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::Result;
use kiban_arch::{ArchConfig, simulate_extract_boundaries};
use kiban_core::{
    diagnostic::Diagnostic,
    plan::{
        BoundaryEnforcement, DEFAULT_FIX_MIN_CONFIDENCE, ExtractToFileConfig, Plan, ReexportPolicy,
        VisibilityPromotion,
    },
};
use kiban_engine::extract_file::{
    ExtractFilePlanResult, ExtractFileRequest, LSP_VERIFIED_EXTRACT_CONFIDENCE,
    list_extractable_decls, plan_extract_to_file,
};
use kiban_lsp_client::{ExecutionSurface, LspBridge, SurfaceMode};
use kiban_syntax::lang::Language;
use serde::Serialize;

use crate::{
    cli::{CliOutput, ExtractFileArgs, resolve_root, usage_error},
    commands::{
        index_cache::{load_or_refresh_index, load_plan_or_default},
        lsp_bridge::open_cli_bridge,
    },
};

/// JSON and terminal output for `kiban refactor extract-file`.
#[derive(Debug, Clone, Serialize)]
pub struct ExtractFileCliOutcome {
    /// True when `--apply` wrote edits to disk.
    pub applied: bool,
    /// Layer and cycle findings on the post-edit graph.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boundary_violations: Vec<Diagnostic>,
    /// True when an active LSP confirmed references and raised confidence.
    pub lsp_verified: bool,
    /// Core move result, import split, header, warnings, and `EditPlan`.
    #[serde(flatten)]
    pub plan_result: ExtractFilePlanResult,
}

pub(crate) fn run_extract_file_cmd(mut args: ExtractFileArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir.take())?;
    let plan = load_plan_or_default(&repo_root)?;
    let cfg = resolve_cli_extract_config(&plan, &args)?;
    let source_rel = normalize_repo_path(&repo_root, &args.source)?;
    let target_rel = normalize_repo_path(&repo_root, &args.target)?;
    let min_confidence = args.min_confidence.unwrap_or(DEFAULT_FIX_MIN_CONFIDENCE);

    let mut bridge = open_cli_bridge(&repo_root, &plan, ExecutionSurface::CliRefactor, args.lsp)?;
    let mut outcome = execute_extract_file_plan(
        &repo_root,
        &plan,
        &source_rel,
        &target_rel,
        &args.symbols,
        &cfg,
        Some(&mut bridge),
        &BTreeMap::new(),
    )?;

    if args.apply
        && outcome.plan_result.applicable
        && let Some(edit_plan) = &outcome.plan_result.edit_plan
        && !edit_plan.files.is_empty()
    {
        let apply_res = edit_plan.apply_atomic(&repo_root, min_confidence)?;
        outcome.applied = !apply_res.skipped_low_confidence && apply_res.files_modified > 0;
    }

    Ok(CliOutput::ExtractFile(Box::new(outcome)))
}

/// Runs the full `extract-to-file` flow with no disk writes.
#[expect(
    clippy::too_many_arguments,
    reason = "orchestrator joining repo root, plan, paths, config, LSP bridge, and open buffer overlay"
)]
pub(crate) fn execute_extract_file_plan(
    repo_root: &Path,
    plan: &Plan,
    source_path: &str,
    target_path: &str,
    symbols: &[String],
    cfg: &ExtractToFileConfig,
    bridge: Option<&mut LspBridge>,
    buffer_overlays: &BTreeMap<String, String>,
) -> Result<ExtractFileCliOutcome> {
    let mut workspace_sources = collect_workspace_sources(repo_root, plan, buffer_overlays)?;
    if !workspace_sources.contains_key(source_path)
        && let Ok(text) = fs::read_to_string(repo_root.join(source_path))
    {
        workspace_sources.insert(source_path.to_owned(), text);
    }
    if !workspace_sources.contains_key(target_path)
        && let Ok(text) = fs::read_to_string(repo_root.join(target_path))
    {
        workspace_sources.insert(target_path.to_owned(), text);
    }

    let (lsp_verified, extra_kept_uses) = query_lsp_references(
        repo_root,
        source_path,
        symbols,
        &mut workspace_sources,
        bridge,
    );

    let req = ExtractFileRequest {
        source_path,
        target_path,
        symbols,
        workspace_sources: &workspace_sources,
        extra_kept_uses: &extra_kept_uses,
    };
    let mut result = plan_extract_to_file(&req, cfg)?;

    if lsp_verified && let Some(ep) = result.edit_plan.as_mut() {
        ep.confidence = LSP_VERIFIED_EXTRACT_CONFIDENCE;
        ep.evidence = Some("tree-sitter+lsp".to_owned());
    }

    let mut boundary_violations = Vec::new();
    if result.applicable
        && cfg.enforce_boundaries != BoundaryEnforcement::Ignore
        && let Some(ep) = &result.edit_plan
    {
        let arch_cfg = ArchConfig::from_plan(plan)?;
        let boundary_res = simulate_extract_boundaries(&workspace_sources, ep, &arch_cfg)?;
        if !boundary_res.is_clean() {
            boundary_violations = boundary_res.violations;
            match cfg.enforce_boundaries {
                BoundaryEnforcement::Error => {
                    let details = boundary_violations
                        .iter()
                        .map(|d| format!("[{}] {}", d.rule_id, d.message))
                        .collect::<Vec<_>>()
                        .join("; ");
                    result.applicable = false;
                    result.blocked_reason =
                        Some(format!("blocked by architecture rule(s): {details}"));
                    result.edit_plan = None;
                }
                BoundaryEnforcement::Warn => {
                    for diag in &boundary_violations {
                        result
                            .warnings
                            .push(format!("[{}] {}", diag.rule_id, diag.message));
                    }
                }
                BoundaryEnforcement::Ignore => {}
            }
        }
    }

    Ok(ExtractFileCliOutcome {
        applied: false,
        boundary_violations,
        lsp_verified,
        plan_result: result,
    })
}

fn resolve_cli_extract_config(plan: &Plan, args: &ExtractFileArgs) -> Result<ExtractToFileConfig> {
    let mut cfg = plan.resolve_extract_to_file_config()?;
    if args.preserve_headers {
        cfg.preserve_headers = true;
    } else if args.no_preserve_headers {
        cfg.preserve_headers = false;
    }
    if let Some(raw) = &args.reexport {
        cfg.reexport_at_origin =
            ReexportPolicy::parse(raw).map_err(|err| usage_error(err.to_string()))?;
    }
    if let Some(raw) = &args.visibility_promotion {
        cfg.visibility_promotion =
            VisibilityPromotion::parse(raw).map_err(|err| usage_error(err.to_string()))?;
    }
    if args.update_callers {
        cfg.update_callers = true;
    } else if args.no_update_callers {
        cfg.update_callers = false;
    }
    if args.allow_boundary_violation {
        if cfg.enforce_boundaries == BoundaryEnforcement::Error {
            cfg.enforce_boundaries = BoundaryEnforcement::Warn;
        }
    } else if let Some(raw) = &args.enforce_boundaries {
        cfg.enforce_boundaries =
            BoundaryEnforcement::parse(raw).map_err(|err| usage_error(err.to_string()))?;
    }
    if args.allow_existing_target {
        cfg.allow_existing_target = true;
    } else if args.no_allow_existing_target {
        cfg.allow_existing_target = false;
    }
    Ok(cfg)
}

fn normalize_repo_path(repo_root: &Path, raw: &Path) -> Result<String> {
    let rel = if raw.is_absolute() {
        let canon_root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
        let stripped = raw
            .strip_prefix(&canon_root)
            .or_else(|_| raw.strip_prefix(repo_root))
            .map_err(|err| {
                usage_error(format!(
                    "path `{}` must reside inside repository root `{}`: {err}",
                    raw.display(),
                    repo_root.display()
                ))
            })?;
        stripped.to_path_buf()
    } else {
        raw.to_path_buf()
    };
    let normalized = rel
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_owned();
    if normalized.is_empty() {
        return Err(usage_error("file path must not be empty"));
    }
    Ok(normalized)
}

fn collect_workspace_sources(
    repo_root: &Path,
    plan: &Plan,
    buffer_overlays: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    let (index, _) = load_or_refresh_index(repo_root, plan)?;
    let mut sources = BTreeMap::new();
    for entry in index.entries() {
        if let Ok(text) = fs::read_to_string(repo_root.join(&entry.path)) {
            sources.insert(entry.path.clone(), text);
        }
    }
    for (rel, text) in buffer_overlays {
        sources.insert(rel.clone(), text.clone());
    }
    Ok(sources)
}

fn query_lsp_references(
    repo_root: &Path,
    source_path: &str,
    symbols: &[String],
    workspace_sources: &mut BTreeMap<String, String>,
    bridge: Option<&mut LspBridge>,
) -> (bool, BTreeSet<String>) {
    let Some(bridge) = bridge.filter(|b| b.mode() != SurfaceMode::Off) else {
        return (false, BTreeSet::new());
    };
    let Some((source_text, lang, items)) =
        workspace_sources.get(source_path).cloned().and_then(|src| {
            let lang = Language::detect(Path::new(source_path), src.as_bytes())?;
            let decls = list_extractable_decls(lang, &src).ok()?;
            Some((src, lang, decls))
        })
    else {
        return (false, BTreeSet::new());
    };

    let requested: BTreeSet<&str> = symbols.iter().map(String::as_str).collect();
    let moved_line_ranges: Vec<(u32, u32)> = items
        .iter()
        .filter(|item| requested.contains(item.name.as_str()))
        .map(|item| {
            let start_line = line_index_at(&source_text, item.full_start);
            let end_line = line_index_at(&source_text, item.end_byte);
            (start_line, end_line)
        })
        .collect();

    let mut verified = false;
    let mut extra_kept_uses = BTreeSet::new();
    for item in items
        .iter()
        .filter(|item| !item.is_inherent_impl && requested.contains(item.name.as_str()))
    {
        let Some(hits) = bridge.references(
            lang.as_key(),
            source_path,
            &source_text,
            item.name_byte_start,
        ) else {
            continue;
        };
        verified = true;
        for hit in hits {
            if hit.path == source_path {
                let inside_moved = moved_line_ranges
                    .iter()
                    .any(|&(s, e)| hit.line >= s && hit.line <= e);
                if !inside_moved {
                    extra_kept_uses.insert(item.name.clone());
                }
            } else if !workspace_sources.contains_key(&hit.path)
                && let Ok(text) = fs::read_to_string(repo_root.join(&hit.path))
            {
                workspace_sources.insert(hit.path, text);
            }
        }
    }
    (verified, extra_kept_uses)
}

fn line_index_at(source: &str, byte_offset: usize) -> u32 {
    let clamped = source.floor_char_boundary(byte_offset.min(source.len()));
    let lines = source
        .get(..clamped)
        .map_or(0, |pfx| pfx.bytes().filter(|&b| b == b'\n').count());
    u32::try_from(lines).unwrap_or(u32::MAX)
}
