//! Graph audit, matrix edges, and hotspots for `kiban/architectureOverview`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use kiban_arch::{
    ArchConfig, AuditArtifactContext, AuditDiffContext, CycleReport, DsmMatrix, DsmOptions,
    EvidencePolicy, ModuleGraph, ModuleRole, build_dsm, render_dsm_html,
    run_architecture_audit_with_graph,
};
use kiban_core::{
    diagnostic::Diagnostic as KibanDiagnostic,
    plan::{PillarScore, Plan, Severity},
};
use kiban_engine::{files::FileScope, ignore_eval::discover_and_filter_files};
use kiban_index::{FileIndexEntry, WorkspaceIndex};
use kiban_map::{
    CollisionConfig, HotspotEntry, MapConfig, MapQuery, SymbolClash, build_map_report,
};
use lsp_server::{Request, Response};
use serde::{Deserialize, Serialize};

use super::{
    INTERNAL_ERROR, INVALID_PARAMS, ViewContextMut, decode_optional_params, encode_ok_response,
};
use crate::lsp::{
    convert::path_to_uri,
    proto::{Position, Range, Uri},
};

const DEFAULT_DSM_DEPTH: usize = 2;
const MAX_OVERVIEW_HOTSPOTS: usize = 25;
const MAX_OVERVIEW_COLLISIONS: usize = 25;

/// Request parameters for `kiban/architectureOverview`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ArchitectureOverviewParams {
    pub(super) dsm_depth: Option<usize>,
    pub(super) focus: Option<String>,
    pub(super) cycles_only: Option<bool>,
}

/// Structured architecture, drift, or reachability finding for tree views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArchFindingDto {
    #[serde(flatten)]
    pub(super) diagnostic: KibanDiagnostic,
    pub(super) uri: Uri,
    pub(super) range: Range,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) related_uris: Vec<Uri>,
}

/// One nominated cycle-breaker edge with file URIs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CycleEdgeDto {
    pub(super) from_path: String,
    pub(super) from_uri: Uri,
    pub(super) to_path: String,
    pub(super) to_uri: Uri,
}

/// Strongly connected module cycle for tree views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CycleViewDto {
    pub(super) members: Vec<String>,
    pub(super) member_uris: Vec<Uri>,
    pub(super) breaker_edges: Vec<CycleEdgeDto>,
}

/// Import resolution mode for one concrete edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum EdgeOrigin {
    Direct,
    Barrel,
}

/// Concrete source import backing one matrix cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConcreteImportEdgeDto {
    #[serde(flatten)]
    pub(super) endpoints: CycleEdgeDto,
    pub(super) line: usize,
    pub(super) raw_specifier: String,
    pub(super) origin: EdgeOrigin,
}

impl ConcreteImportEdgeDto {
    const fn new(
        endpoints: CycleEdgeDto,
        line: usize,
        raw_specifier: String,
        origin: EdgeOrigin,
    ) -> Self {
        Self {
            endpoints,
            line,
            raw_specifier,
            origin,
        }
    }
}

/// Concrete edges grouped by matrix cell `(row, col)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DsmCellEdgesDto {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) from_group: String,
    pub(super) to_group: String,
    pub(super) is_cycle: bool,
    pub(super) is_violation: bool,
    pub(super) edges: Vec<ConcreteImportEdgeDto>,
}

/// Matrix enriched with clickable per-cell import edges and offline HTML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DsmMatrixWithEdgesDto {
    #[serde(flatten)]
    pub(super) matrix: DsmMatrix,
    pub(super) cell_edges: Vec<DsmCellEdgesDto>,
    pub(super) html: String,
}

/// Health summary flattened into [`ArchitectureOverviewResponse`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OverviewHealthDto {
    pub(super) health_score: f64,
    pub(super) health_pillars: Vec<PillarScore>,
}

impl OverviewHealthDto {
    const fn new(health_score: f64, health_pillars: Vec<PillarScore>) -> Self {
        Self {
            health_score,
            health_pillars,
        }
    }
}

/// Response payload for `kiban/architectureOverview`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArchitectureOverviewResponse {
    pub(super) warmed: bool,
    #[serde(flatten)]
    pub(super) health: OverviewHealthDto,
    pub(super) layers: Vec<ArchFindingDto>,
    pub(super) cycles: Vec<CycleViewDto>,
    pub(super) drift: Vec<ArchFindingDto>,
    pub(super) reachability: Vec<ArchFindingDto>,
    pub(super) dsm: DsmMatrixWithEdgesDto,
    pub(super) hotspots: Vec<HotspotEntry>,
    pub(super) collisions: Vec<SymbolClash>,
}

/// Handles `kiban/architectureOverview`.
pub(in crate::lsp) fn handle_architecture_overview_request(
    ctx: &mut ViewContextMut<'_>,
    req: Request,
) -> Response {
    let params = match decode_optional_params::<ArchitectureOverviewParams>(req.params) {
        Ok(parsed) => parsed,
        Err(msg) => return Response::new_err(req.id, INVALID_PARAMS, msg),
    };
    match build_architecture_overview_response(ctx, &params) {
        Ok(response) => encode_ok_response(req.id, &response),
        Err(err) => Response::new_err(req.id, INTERNAL_ERROR, err),
    }
}

pub(super) fn build_architecture_overview_response(
    ctx: &mut ViewContextMut<'_>,
    params: &ArchitectureOverviewParams,
) -> Result<ArchitectureOverviewResponse, String> {
    let arch_cfg = ArchConfig::from_plan(ctx.plan).map_err(|err| err.to_string())?;
    ctx.pool.refresh_closed_files_from_disk(
        ctx.repo_root,
        ctx.plan,
        ctx.duplicate_runner,
        ctx.dynamic_grammars,
        ctx.open_paths,
    );
    let entries: Vec<FileIndexEntry> = ctx.pool.index().entries().cloned().collect();
    let md_paths = if arch_cfg.line_anchor.enabled && arch_cfg.line_anchor.severity != Severity::Off
    {
        if ctx.pool.is_warmed() {
            ctx.pool.markdown_paths()
        } else {
            discover_markdown_paths(ctx.repo_root, ctx.plan)
        }
    } else {
        Vec::new()
    };
    let (overrides, edge_cache) = ctx.pool.graph_inputs();
    let mut graph =
        ModuleGraph::build_with_overrides(ctx.repo_root, &entries, overrides, edge_cache);
    let report = run_architecture_audit_with_graph(
        ctx.repo_root,
        &entries,
        &md_paths,
        &arch_cfg,
        &mut graph,
        &AuditDiffContext::default(),
        &AuditArtifactContext::default(),
        EvidencePolicy::FromConfig,
    )
    .map_err(|err| err.to_string())?;

    let mut layers = Vec::new();
    let mut drift = Vec::new();
    let mut reachability = Vec::new();
    for diag in &report.diagnostics {
        let dto = to_arch_finding_dto(ctx.repo_root, diag);
        match diag.rule_id.as_str() {
            id if id.starts_with("arch/drift/") => drift.push(dto),
            id if id.starts_with("arch/reachability/") => reachability.push(dto),
            id if id.starts_with("arch/cycle") => {}
            _ => layers.push(dto),
        }
    }

    let cycles: Vec<CycleViewDto> = report
        .cycles
        .iter()
        .map(|cycle| to_cycle_view_dto(ctx.repo_root, cycle))
        .collect();

    let dsm_opts = DsmOptions {
        depth: params.dsm_depth.unwrap_or(DEFAULT_DSM_DEPTH),
        focus: params.focus.clone(),
        cycles_only: params.cycles_only.unwrap_or(false),
    };
    let dsm = build_dsm_with_edges(ctx.repo_root, &graph, &dsm_opts, &layers);
    let (hotspots, collisions) = build_hotspots_and_collisions(ctx.plan, ctx.pool.index());

    Ok(ArchitectureOverviewResponse {
        warmed: ctx.pool.is_warmed(),
        health: OverviewHealthDto::new(report.health.overall_score, report.health.pillars),
        layers,
        cycles,
        drift,
        reachability,
        dsm,
        hotspots,
        collisions,
    })
}

pub(super) fn build_dsm_with_edges(
    repo_root: &Path,
    graph: &ModuleGraph,
    opts: &DsmOptions,
    layer_findings: &[ArchFindingDto],
) -> DsmMatrixWithEdgesDto {
    let matrix = build_dsm(graph, opts);
    let html = render_dsm_html(&matrix);
    let label_to_idx: BTreeMap<&str, usize> = matrix
        .labels
        .iter()
        .enumerate()
        .map(|(idx, lbl)| (lbl.as_str(), idx))
        .collect();

    let violation_sites: BTreeSet<(&str, usize, &str)> = layer_findings
        .iter()
        .filter(|f| {
            matches!(
                f.diagnostic.rule_id.as_str(),
                "arch/layer" | "arch/forbidden" | "arch/independence" | "arch/protected"
            )
        })
        .flat_map(|f| {
            f.diagnostic.related.iter().map(move |rel| {
                (
                    f.diagnostic.path.as_str(),
                    f.diagnostic.span.line.max(1),
                    rel.path.as_str(),
                )
            })
        })
        .collect();

    let mut grouped: BTreeMap<(usize, usize), (bool, Vec<ConcreteImportEdgeDto>)> = BTreeMap::new();
    for edge in &graph.edges {
        if edge.is_dev {
            continue;
        }
        let (Some(src), Some(dst)) = (graph.nodes.get(edge.from), graph.nodes.get(edge.to)) else {
            continue;
        };
        if matches!(src.role, ModuleRole::External | ModuleRole::Test)
            || matches!(dst.role, ModuleRole::External | ModuleRole::Test)
        {
            continue;
        }
        let src_label = group_label(&src.path, opts.depth);
        let dst_label = group_label(&dst.path, opts.depth);
        let (Some(&row), Some(&col)) = (
            label_to_idx.get(src_label.as_str()),
            label_to_idx.get(dst_label.as_str()),
        ) else {
            continue;
        };
        if row == col {
            continue;
        }
        let edge_violates =
            violation_sites.contains(&(src.path.as_str(), edge.line.max(1), dst.path.as_str()));
        let entry = grouped
            .entry((row, col))
            .or_insert_with(|| (false, Vec::new()));
        entry.0 |= edge_violates;
        let origin = if edge.is_indirect { EdgeOrigin::Barrel } else { EdgeOrigin::Direct };
        let endpoints = CycleEdgeDto {
            from_path: src.path.clone(),
            from_uri: path_to_uri(repo_root, &src.path),
            to_path: dst.path.clone(),
            to_uri: path_to_uri(repo_root, &dst.path),
        };
        entry.1.push(ConcreteImportEdgeDto::new(
            endpoints,
            edge.line,
            edge.raw_specifier.clone(),
            origin,
        ));
    }

    let cell_edges = grouped
        .into_iter()
        .map(|((row, col), (is_violation, edges))| {
            let row_block = matrix.cycle_blocks.get(row).copied().flatten();
            let col_block = matrix.cycle_blocks.get(col).copied().flatten();
            DsmCellEdgesDto {
                row,
                col,
                from_group: matrix.labels.get(row).cloned().unwrap_or_default(),
                to_group: matrix.labels.get(col).cloned().unwrap_or_default(),
                is_cycle: row_block.is_some() && row_block == col_block,
                is_violation,
                edges,
            }
        })
        .collect();

    DsmMatrixWithEdgesDto {
        matrix,
        cell_edges,
        html,
    }
}

fn build_hotspots_and_collisions(
    plan: &Plan,
    index: &WorkspaceIndex,
) -> (Vec<HotspotEntry>, Vec<SymbolClash>) {
    let map_cfg = plan
        .overrides
        .get("map")
        .and_then(|val| MapConfig::from_json_override(val).ok())
        .unwrap_or_default();
    let col_cfg = plan
        .overrides
        .get("collisions")
        .and_then(|val| CollisionConfig::from_json_override(val).ok())
        .unwrap_or_default();
    let query = MapQuery {
        include_hotspots: true,
        ..MapQuery::default()
    };
    let mut report = build_map_report(index, &map_cfg, &col_cfg, &query);
    report.hotspots.truncate(MAX_OVERVIEW_HOTSPOTS);
    report.clashes.truncate(MAX_OVERVIEW_COLLISIONS);
    (report.hotspots, report.clashes)
}

fn to_arch_finding_dto(repo_root: &Path, diag: &KibanDiagnostic) -> ArchFindingDto {
    let start_line = u32::try_from(diag.span.line.saturating_sub(1)).unwrap_or(0);
    let start_char = u32::try_from(diag.span.column.saturating_sub(1)).unwrap_or(0);
    let end_line = u32::try_from(diag.span.end_line.saturating_sub(1)).unwrap_or(start_line);
    let end_char = u32::try_from(diag.span.end_column.saturating_sub(1)).unwrap_or(start_char);
    let related_uris = diag
        .related
        .iter()
        .map(|rel| path_to_uri(repo_root, &rel.path))
        .collect();
    ArchFindingDto {
        uri: path_to_uri(repo_root, &diag.path),
        range: Range {
            start: Position {
                line: start_line,
                character: start_char,
            },
            end: Position {
                line: end_line,
                character: end_char,
            },
        },
        diagnostic: diag.clone(),
        related_uris,
    }
}

fn to_cycle_view_dto(repo_root: &Path, cycle: &CycleReport) -> CycleViewDto {
    let member_uris = cycle
        .member_paths
        .iter()
        .map(|path| path_to_uri(repo_root, path))
        .collect();
    let breaker_edges = cycle
        .breaker_edges
        .iter()
        .map(|(from_path, to_path)| CycleEdgeDto {
            from_path: from_path.clone(),
            from_uri: path_to_uri(repo_root, from_path),
            to_path: to_path.clone(),
            to_uri: path_to_uri(repo_root, to_path),
        })
        .collect();
    CycleViewDto {
        members: cycle.member_paths.clone(),
        member_uris,
        breaker_edges,
    }
}

fn discover_markdown_paths(repo_root: &Path, plan: &Plan) -> Vec<String> {
    let Ok((files, _audit)) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &plan.ignore,
        &FileScope::All,
    ) else {
        return Vec::new();
    };
    files
        .into_iter()
        .filter(|file| {
            Path::new(&file.display_path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .map(|file| file.display_path)
        .collect()
}

fn group_label(path: &str, depth: usize) -> String {
    if depth == 0 {
        return path.to_owned();
    }
    path.split('/')
        .filter(|seg| !seg.is_empty())
        .take(depth)
        .collect::<Vec<_>>()
        .join("/")
}
