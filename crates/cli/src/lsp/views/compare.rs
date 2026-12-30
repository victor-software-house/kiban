//! Side-by-side compare data (`kiban/clusterCompare`) with parameter holes and
//! gap line highlights.

mod align;

use std::{collections::BTreeMap, path::Path};

use kiban_core::plan::Plan;
use kiban_duplicates::{
    CloneCluster, CloneIdentity, ClusterSite,
    refactor::{CloneSite, PlacementCandidate, RefactorConfig, plan_extract_refactor},
};
use kiban_syntax::{Parser, lang::Language};
use lsp_server::{Request, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(super) use self::align::compute_holes_and_gaps;
use super::{
    INTERNAL_ERROR, INVALID_PARAMS, ViewContext, cached_workspace_source, encode_ok_response,
    site_span_to_range,
};
use crate::{
    commands::refactor::enclosing_block_end,
    lsp::{
        convert::path_to_uri,
        proto::{Position, Range, Uri},
        workspace::WorkspacePool,
    },
};

const DEFAULT_CONTEXT_LINES: usize = 3;
const MAX_CONTEXT_LINES: usize = 50;

const fn default_right_site_index() -> usize {
    1
}

/// Request parameters for `kiban/clusterCompare`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClusterCompareParams {
    pub(super) fingerprint: String,
    #[serde(default)]
    pub(super) left_site_index: usize,
    #[serde(default = "default_right_site_index")]
    pub(super) right_site_index: usize,
    #[serde(default)]
    pub(super) context_lines: Option<usize>,
}

/// One side of a focused side-by-side clone diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CompareSideDto {
    pub(super) site_index: usize,
    pub(super) path: String,
    pub(super) uri: Uri,
    pub(super) language_id: String,
    pub(super) content: String,
    pub(super) slice_start_line: usize,
    pub(super) clone_start_line: usize,
    pub(super) clone_end_line: usize,
    pub(super) clone_range_in_slice: Range,
    pub(super) real_range: Range,
}

/// Parameterized leaf difference between two clone sites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HoleHighlightDto {
    pub(super) param_name: String,
    pub(super) left_range: Range,
    pub(super) right_range: Range,
    pub(super) left_text: String,
    pub(super) right_text: String,
}

/// Side on which a gapped line appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum GapSide {
    Left,
    Right,
}

/// Edit kind for a gapped line in a Tier-2 or Tier-3 clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum GapReason {
    Inserted,
    Deleted,
}

/// Highlight for a non-matching line in a gapped clone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GapHighlightDto {
    pub(super) side: GapSide,
    pub(super) line: u32,
    pub(super) reason: GapReason,
}

/// Response payload for `kiban/clusterCompare`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClusterCompareResponse {
    #[serde(flatten)]
    pub(super) identity: CloneIdentity,
    pub(super) site_count: usize,
    pub(super) left: CompareSideDto,
    pub(super) right: CompareSideDto,
    pub(super) holes: Vec<HoleHighlightDto>,
    pub(super) gaps: Vec<GapHighlightDto>,
    pub(super) extract_applicable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) extract_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) not_applicable_reason: Option<String>,
}

enum CompareError {
    OutOfBounds,
    UnreadableSource(String),
}

/// Handles `kiban/clusterCompare`.
pub(in crate::lsp) fn handle_cluster_compare_request(
    ctx: &ViewContext<'_>,
    req: Request,
) -> Response {
    let params: ClusterCompareParams = match serde_json::from_value(req.params) {
        Ok(parsed) => parsed,
        Err(err) => {
            return Response::new_err(req.id, INVALID_PARAMS, format!("invalid params: {err}"));
        }
    };
    let clusters = if ctx.duplicates_enabled {
        ctx.pool.detect_clone_clusters(ctx.plan)
    } else {
        Vec::new()
    };
    let Some(cluster) = clusters
        .into_iter()
        .find(|item| item.identity.fingerprint == params.fingerprint)
    else {
        return Response::new_ok(req.id, Value::Null);
    };
    match build_cluster_compare_response(ctx.repo_root, ctx.plan, ctx.pool, &cluster, &params) {
        Ok(response) => encode_ok_response(req.id, &response),
        Err(CompareError::OutOfBounds) => Response::new_err(
            req.id,
            INVALID_PARAMS,
            "requested site indices are out of bounds for cluster".to_owned(),
        ),
        Err(CompareError::UnreadableSource(path)) => Response::new_err(
            req.id,
            INTERNAL_ERROR,
            format!("failed to read clone site source {path}"),
        ),
    }
}

fn build_cluster_compare_response(
    repo_root: &Path,
    plan: &Plan,
    pool: &WorkspacePool,
    cluster: &CloneCluster,
    params: &ClusterCompareParams,
) -> Result<ClusterCompareResponse, CompareError> {
    let left_site = cluster
        .sites
        .get(params.left_site_index)
        .ok_or(CompareError::OutOfBounds)?;
    let right_site = cluster
        .sites
        .get(params.right_site_index)
        .ok_or(CompareError::OutOfBounds)?;
    let context_lines = params
        .context_lines
        .unwrap_or(DEFAULT_CONTEXT_LINES)
        .min(MAX_CONTEXT_LINES);

    let mut source_cache: BTreeMap<String, Option<String>> = BTreeMap::new();
    let left_src = cached_workspace_source(repo_root, pool, &mut source_cache, &left_site.path)
        .ok_or_else(|| CompareError::UnreadableSource(left_site.path.clone()))?
        .to_owned();
    let right_src = cached_workspace_source(repo_root, pool, &mut source_cache, &right_site.path)
        .ok_or_else(|| CompareError::UnreadableSource(right_site.path.clone()))?
        .to_owned();
    let left_pane = build_compare_side(
        repo_root,
        &left_src,
        left_site,
        params.left_site_index,
        context_lines,
    );
    let right_pane = build_compare_side(
        repo_root,
        &right_src,
        right_site,
        params.right_site_index,
        context_lines,
    );

    let lang = Language::detect(Path::new(&left_site.path), left_src.as_bytes());
    let (holes, gaps) = compute_holes_and_gaps(
        lang,
        (&left_src, left_site, left_pane.slice_start_line),
        (&right_src, right_site, right_pane.slice_start_line),
    );
    let (extract_applicable, extract_summary, not_applicable_reason) =
        summarize_extractability(repo_root, plan, pool, &mut source_cache, cluster);

    Ok(ClusterCompareResponse {
        identity: cluster.identity.clone(),
        site_count: cluster.sites.len(),
        left: left_pane,
        right: right_pane,
        holes,
        gaps,
        extract_applicable,
        extract_summary,
        not_applicable_reason,
    })
}

fn build_compare_side(
    repo_root: &Path,
    source: &str,
    site: &ClusterSite,
    site_index: usize,
    context_lines: usize,
) -> CompareSideDto {
    let lines: Vec<&str> = source.lines().collect();
    let total_lines = lines.len().max(1);
    let clone_start_line = site.span.line.max(1).min(total_lines);
    let clone_end_line = site.span.end_line.max(clone_start_line).min(total_lines);
    let slice_start_line = clone_start_line.saturating_sub(context_lines).max(1);
    let slice_end_line = clone_end_line
        .saturating_add(context_lines)
        .min(total_lines);
    let start_idx = slice_start_line.saturating_sub(1);
    let content = lines
        .get(start_idx..slice_end_line)
        .map_or_else(String::new, |window| window.join("\n"));

    let real_range = site_span_to_range(source, site);
    let line_offset = u32::try_from(start_idx).unwrap_or(0);
    let clone_range_in_slice = Range {
        start: Position {
            line: real_range.start.line.saturating_sub(line_offset),
            character: real_range.start.character,
        },
        end: Position {
            line: real_range.end.line.saturating_sub(line_offset),
            character: real_range.end.character,
        },
    };
    let language_id = detect_vscode_language_id(&site.path, source);

    CompareSideDto {
        site_index,
        path: site.path.clone(),
        uri: path_to_uri(repo_root, &site.path),
        language_id: language_id.to_owned(),
        content,
        slice_start_line,
        clone_start_line,
        clone_end_line,
        clone_range_in_slice,
        real_range,
    }
}

fn summarize_extractability(
    repo_root: &Path,
    plan: &Plan,
    pool: &WorkspacePool,
    source_cache: &mut BTreeMap<String, Option<String>>,
    cluster: &CloneCluster,
) -> (bool, Option<String>, Option<String>) {
    let Some((sites, placements)) =
        build_cluster_refactor_inputs(repo_root, pool, source_cache, cluster)
    else {
        return (false, None, None);
    };
    let cfg = RefactorConfig::from_plan(plan).unwrap_or_default();
    match plan_extract_refactor("extracted_shared_helper", &sites, &placements, &cfg) {
        Ok(outcome) => {
            let reason = outcome
                .not_applicable_reason
                .and_then(|r| serde_json::to_value(r).ok())
                .and_then(|v| v.as_str().map(ToOwned::to_owned));
            (outcome.applicable, Some(outcome.message), reason)
        }
        Err(_) => (false, None, None),
    }
}

fn build_cluster_refactor_inputs(
    repo_root: &Path,
    pool: &WorkspacePool,
    source_cache: &mut BTreeMap<String, Option<String>>,
    cluster: &CloneCluster,
) -> Option<(Vec<CloneSite>, Vec<PlacementCandidate>)> {
    let mut parser = Parser::new();
    let mut sites = Vec::with_capacity(cluster.sites.len());
    let mut placements = Vec::with_capacity(cluster.sites.len());
    let mut shared_lang: Option<Language> = None;

    for site in &cluster.sites {
        let src = cached_workspace_source(repo_root, pool, source_cache, &site.path)?.to_owned();
        let lang = Language::detect(Path::new(&site.path), src.as_bytes()).filter(|&detected| {
            shared_lang.is_none_or(|prev| prev == detected)
                && site.span.byte_start < site.span.byte_end
                && site.span.byte_end <= src.len()
        })?;
        shared_lang = Some(lang);
        let byte_start = site.span.byte_start;
        let byte_end = site.span.byte_end;
        let block_end = enclosing_block_end(&mut parser, lang, &src, byte_start, byte_end);
        sites.push(CloneSite {
            path: site.path.clone(),
            lang,
            source: src.clone(),
            byte_start,
            byte_end,
            post_region_source: src.get(byte_end..block_end).unwrap_or("").to_owned(),
        });
        placements.push(PlacementCandidate {
            path: site.path.clone(),
            fan_in: 0,
            introduces_cycle: false,
        });
    }
    Some((sites, placements))
}

fn detect_vscode_language_id(path: &str, source: &str) -> &'static str {
    match Language::detect(Path::new(path), source.as_bytes()) {
        Some(Language::Rust) => "rust",
        Some(Language::TypeScript) => "typescript",
        Some(Language::Tsx) => "typescriptreact",
        Some(Language::Go) => "go",
        Some(Language::Python) => "python",
        Some(Language::Swift) => "swift",
        Some(Language::Nix) => "nix",
        Some(Language::Bash) => "shellscript",
        Some(Language::Luau) => "luau",
        Some(Language::Toml) => "toml",
        Some(Language::Yaml) => "yaml",
        None => "plaintext",
    }
}
