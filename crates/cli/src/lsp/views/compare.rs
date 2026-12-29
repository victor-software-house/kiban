//! Side-by-side compare data (`kiban/clusterCompare`) with parameter holes and
//! gap line highlights.

use std::{collections::BTreeMap, path::Path};

use kiban_core::plan::Plan;
use kiban_duplicates::{
    CloneCluster, ClusterSite,
    refactor::{CloneSite, PlacementCandidate, RefactorConfig, plan_extract_refactor},
};
use kiban_syntax::{Node, Parser, lang::Language};
use lsp_server::{Request, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    INTERNAL_ERROR, INVALID_PARAMS, ViewContext, cached_workspace_source, encode_ok_response,
    open_buffer_map, site_span_to_range, slice_for_site,
};
use crate::{
    commands::refactor::enclosing_block_end,
    lsp::{
        convert::{byte_offset_to_position, path_to_uri},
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
    pub(super) fingerprint: String,
    pub(super) tier: u8,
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
        .find(|item| item.fingerprint == params.fingerprint)
    else {
        return Response::new_ok(req.id, Value::Null);
    };
    let open_buffers = open_buffer_map(ctx.documents);
    match build_cluster_compare_response(
        ctx.repo_root,
        ctx.plan,
        &open_buffers,
        ctx.pool,
        &cluster,
        &params,
    ) {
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
    open_buffers: &BTreeMap<String, String>,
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
    let left_src = cached_workspace_source(
        repo_root,
        open_buffers,
        pool,
        &mut source_cache,
        &left_site.path,
    )
    .ok_or_else(|| CompareError::UnreadableSource(left_site.path.clone()))?
    .to_owned();
    let right_src = cached_workspace_source(
        repo_root,
        open_buffers,
        pool,
        &mut source_cache,
        &right_site.path,
    )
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
    let (extract_applicable, extract_summary, not_applicable_reason) = summarize_extractability(
        repo_root,
        plan,
        open_buffers,
        pool,
        &mut source_cache,
        cluster,
    );

    Ok(ClusterCompareResponse {
        fingerprint: cluster.fingerprint.clone(),
        tier: cluster.tier,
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

struct LeafToken {
    node_name: String,
    text: String,
    byte_start: usize,
    byte_end: usize,
}

pub(super) fn compute_holes_and_gaps(
    lang: Option<Language>,
    left: (&str, &ClusterSite, usize),
    right: (&str, &ClusterSite, usize),
) -> (Vec<HoleHighlightDto>, Vec<GapHighlightDto>) {
    let (left_src, left_site, left_slice_start) = left;
    let (right_src, right_site, right_slice_start) = right;
    let holes = lang
        .map(|builtin| {
            let left_leaves = extract_site_leaves(builtin, left_src, left_site);
            let right_leaves = extract_site_leaves(builtin, right_src, right_site);
            align_leaf_holes(
                left_src,
                left_slice_start,
                &left_leaves,
                right_src,
                right_slice_start,
                &right_leaves,
            )
        })
        .unwrap_or_default();

    let left_slice = slice_for_site(left_src, left_site);
    let right_slice = slice_for_site(right_src, right_site);
    let gaps = if holes.is_empty() {
        compute_line_gaps(
            left_slice,
            left_site.span.line.saturating_sub(left_slice_start),
            right_slice,
            right_site.span.line.saturating_sub(right_slice_start),
        )
    } else {
        Vec::new()
    };
    (holes, gaps)
}

fn extract_site_leaves(lang: Language, source: &str, site: &ClusterSite) -> Vec<LeafToken> {
    let mut parser = Parser::new();
    let Some(tree) = lang
        .try_grammar()
        .filter(|grammar| parser.set_language(grammar).is_ok())
        .and_then(|_| parser.parse(source, None))
    else {
        return Vec::new();
    };
    collect_leaves_in_range(
        tree.root_node(),
        source.as_bytes(),
        site.span.byte_start,
        site.span.byte_end,
    )
}

fn collect_leaves_in_range(
    root: Node<'_>,
    bytes: &[u8],
    range_start: usize,
    range_end: usize,
) -> Vec<LeafToken> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let is_atomic_string = matches!(
            node.kind(),
            "string_literal"
                | "raw_string_literal"
                | "string"
                | "interpreted_string_literal"
                | "template_string"
        );
        if (node.child_count() == 0 || is_atomic_string)
            && !node.is_extra()
            && node.start_byte() >= range_start
            && node.end_byte() <= range_end
            && let Some(text) = bytes
                .get(node.start_byte()..node.end_byte())
                .and_then(|slice| str::from_utf8(slice).ok())
        {
            out.push(LeafToken {
                node_name: node.kind().to_owned(),
                text: text.to_owned(),
                byte_start: node.start_byte(),
                byte_end: node.end_byte(),
            });
            if is_atomic_string {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return out;
                    }
                }
                continue;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn align_leaf_holes(
    left_src: &str,
    left_slice_start: usize,
    left_leaves: &[LeafToken],
    right_src: &str,
    right_slice_start: usize,
    right_leaves: &[LeafToken],
) -> Vec<HoleHighlightDto> {
    if left_leaves.is_empty()
        || left_leaves.len() != right_leaves.len()
        || !left_leaves
            .iter()
            .zip(right_leaves)
            .all(|(l, r)| l.node_name == r.node_name)
    {
        return Vec::new();
    }
    let left_offset = u32::try_from(left_slice_start.saturating_sub(1)).unwrap_or(0);
    let right_offset = u32::try_from(right_slice_start.saturating_sub(1)).unwrap_or(0);
    let mut pair_to_param: BTreeMap<(&str, &str), String> = BTreeMap::new();
    let mut holes = Vec::new();

    for (l, r) in left_leaves.iter().zip(right_leaves) {
        if l.text == r.text {
            continue;
        }
        let next_idx = pair_to_param.len();
        let param_name = pair_to_param
            .entry((l.text.as_str(), r.text.as_str()))
            .or_insert_with(|| format!("p{next_idx}"))
            .clone();
        holes.push(HoleHighlightDto {
            param_name,
            left_range: byte_range_in_slice(left_src, l.byte_start, l.byte_end, left_offset),
            right_range: byte_range_in_slice(right_src, r.byte_start, r.byte_end, right_offset),
            left_text: l.text.clone(),
            right_text: r.text.clone(),
        });
    }
    holes
}

fn byte_range_in_slice(source: &str, start: usize, end: usize, line_offset: u32) -> Range {
    let start_pos = byte_offset_to_position(source, start);
    let end_pos = byte_offset_to_position(source, end);
    Range {
        start: Position {
            line: start_pos.line.saturating_sub(line_offset),
            character: start_pos.character,
        },
        end: Position {
            line: end_pos.line.saturating_sub(line_offset),
            character: end_pos.character,
        },
    }
}

fn compute_line_gaps(
    left_slice: &str,
    left_base_line: usize,
    right_slice: &str,
    right_base_line: usize,
) -> Vec<GapHighlightDto> {
    let left_lines: Vec<&str> = left_slice.lines().map(str::trim).collect();
    let right_lines: Vec<&str> = right_slice.lines().map(str::trim).collect();
    if left_lines.len() == right_lines.len()
        && left_lines.iter().zip(&right_lines).all(|(a, b)| a == b)
    {
        return Vec::new();
    }
    let (m, n) = (left_lines.len(), right_lines.len());
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            let val = if left_lines.get(i) == right_lines.get(j) {
                dp.get(i + 1)
                    .and_then(|row| row.get(j + 1))
                    .copied()
                    .unwrap_or(0)
                    + 1
            } else {
                let down = dp
                    .get(i + 1)
                    .and_then(|row| row.get(j))
                    .copied()
                    .unwrap_or(0);
                let across = dp
                    .get(i)
                    .and_then(|row| row.get(j + 1))
                    .copied()
                    .unwrap_or(0);
                down.max(across)
            };
            if let Some(cell) = dp.get_mut(i).and_then(|row| row.get_mut(j)) {
                *cell = val;
            }
        }
    }

    let mut gaps = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if left_lines.get(i) == right_lines.get(j) {
            i += 1;
            j += 1;
        } else {
            let down = dp
                .get(i + 1)
                .and_then(|row| row.get(j))
                .copied()
                .unwrap_or(0);
            let across = dp
                .get(i)
                .and_then(|row| row.get(j + 1))
                .copied()
                .unwrap_or(0);
            if down >= across {
                gaps.push(GapHighlightDto {
                    side: GapSide::Left,
                    line: u32::try_from(left_base_line + i).unwrap_or(0),
                    reason: GapReason::Deleted,
                });
                i += 1;
            } else {
                gaps.push(GapHighlightDto {
                    side: GapSide::Right,
                    line: u32::try_from(right_base_line + j).unwrap_or(0),
                    reason: GapReason::Inserted,
                });
                j += 1;
            }
        }
    }
    for rem in i..m {
        gaps.push(GapHighlightDto {
            side: GapSide::Left,
            line: u32::try_from(left_base_line + rem).unwrap_or(0),
            reason: GapReason::Deleted,
        });
    }
    for rem in j..n {
        gaps.push(GapHighlightDto {
            side: GapSide::Right,
            line: u32::try_from(right_base_line + rem).unwrap_or(0),
            reason: GapReason::Inserted,
        });
    }
    gaps
}

fn summarize_extractability(
    repo_root: &Path,
    plan: &Plan,
    open_buffers: &BTreeMap<String, String>,
    pool: &WorkspacePool,
    source_cache: &mut BTreeMap<String, Option<String>>,
    cluster: &CloneCluster,
) -> (bool, Option<String>, Option<String>) {
    let Some((sites, placements)) =
        build_cluster_refactor_inputs(repo_root, open_buffers, pool, source_cache, cluster)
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
    open_buffers: &BTreeMap<String, String>,
    pool: &WorkspacePool,
    source_cache: &mut BTreeMap<String, Option<String>>,
    cluster: &CloneCluster,
) -> Option<(Vec<CloneSite>, Vec<PlacementCandidate>)> {
    let mut parser = Parser::new();
    let mut sites = Vec::with_capacity(cluster.sites.len());
    let mut placements = Vec::with_capacity(cluster.sites.len());
    let mut shared_lang: Option<Language> = None;

    for site in &cluster.sites {
        let src = cached_workspace_source(repo_root, open_buffers, pool, source_cache, &site.path)?
            .to_owned();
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
