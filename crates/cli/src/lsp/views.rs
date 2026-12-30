//! Custom `kiban/*` LSP view handlers for editor explorers and diff panels.

mod arch;
mod compare;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_core::{
    plan::{GrammarsCliOverrides, Plan},
    trust::TrustLevel,
};
use kiban_duplicates::{CloneCluster, CloneIdentity, ClusterSite, SiteMetrics};
use kiban_engine::{duplicates::DuplicateRunner, structure::load_baseline_optional};
use kiban_index::WorkspaceIndex;
use kiban_syntax::dynamic::DynamicGrammarRegistry;
use lsp_server::{Request, RequestId, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(super) use self::{
    arch::handle_architecture_overview_request, compare::handle_cluster_compare_request,
};
use super::{
    convert::{byte_offset_to_position, path_to_uri},
    proto::{Position, Range, Uri},
    trust::active_callback_ids,
    workspace::WorkspacePool,
};
use crate::{cli::current_host_os, commands::lsp_bridge::resolve_contained_file};

pub(super) const INVALID_PARAMS: i32 = -32602;
pub(super) const INTERNAL_ERROR: i32 = -32603;

/// Shared borrowed session state passed to read-only `kiban/*` view handlers.
pub(super) struct ViewContext<'a> {
    pub(super) repo_root: &'a Path,
    pub(super) plan: &'a Plan,
    pub(super) pool: &'a WorkspacePool,
    pub(super) duplicates_enabled: bool,
}

/// Mutable session context for views that refresh closed files and cached
/// graph edges.
pub(super) struct ViewContextMut<'a> {
    pub(super) repo_root: &'a Path,
    pub(super) plan: &'a Plan,
    pub(super) pool: &'a mut WorkspacePool,
    pub(super) duplicate_runner: Option<&'a DuplicateRunner>,
    pub(super) dynamic_grammars: &'a DynamicGrammarRegistry,
    pub(super) open_paths: &'a BTreeSet<String>,
}

/// Sort mode for `kiban/workspaceDuplicates`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum DuplicateGroupBy {
    #[default]
    Roi,
    Tier,
    Path,
}

/// Request parameters for `kiban/workspaceDuplicates`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct WorkspaceDuplicatesParams {
    pub(super) group_by: DuplicateGroupBy,
    pub(super) min_tokens: Option<usize>,
}

/// 1-based inclusive line bounds for a [`CloneSiteView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SiteLines {
    pub(super) line: usize,
    pub(super) end_line: usize,
}

impl SiteLines {
    pub(super) const fn new(line: usize, end_line: usize) -> Self {
        Self { line, end_line }
    }
}

/// One site inside a [`CloneClusterView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CloneSiteView {
    pub(super) path: String,
    pub(super) uri: Uri,
    pub(super) range: Range,
    #[serde(flatten)]
    pub(super) lines: SiteLines,
    #[serde(flatten)]
    pub(super) metrics: SiteMetrics,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) symbol: Option<String>,
    pub(super) preview: String,
}

/// One clone cluster returned by `kiban/workspaceDuplicates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CloneClusterView {
    #[serde(flatten)]
    pub(super) identity: CloneIdentity,
    pub(super) similarity_percent: u8,
    pub(super) max_tokens: usize,
    pub(super) max_lines: usize,
    pub(super) estimated_savings_lines: usize,
    pub(super) sites: Vec<CloneSiteView>,
}

/// Response payload for `kiban/workspaceDuplicates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkspaceDuplicatesResponse {
    pub(super) warmed: bool,
    pub(super) clusters: Vec<CloneClusterView>,
    pub(super) total_sites: usize,
    pub(super) estimated_savings_lines: usize,
}

/// Response payload for `kiban/trustStatus`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrustStatusResponse {
    pub(super) trusted: bool,
    pub(super) pending_callbacks: Vec<String>,
    pub(super) pending_dynamic_grammars: Vec<String>,
    pub(super) trust_command: String,
}

/// Handles `kiban/workspaceDuplicates`.
pub(super) fn handle_workspace_duplicates_request(ctx: &ViewContext<'_>, req: Request) -> Response {
    let params = match decode_optional_params::<WorkspaceDuplicatesParams>(req.params) {
        Ok(parsed) => parsed,
        Err(msg) => return Response::new_err(req.id, INVALID_PARAMS, msg),
    };
    let response = build_workspace_duplicates_response(ctx, &params);
    encode_ok_response(req.id, &response)
}

/// Handles `kiban/trustStatus`.
pub(super) fn handle_trust_status_request(
    plan: &Plan,
    grammars_cli: &GrammarsCliOverrides,
    trust: TrustLevel,
    req: Request,
) -> Response {
    let response = build_trust_status_response(plan, grammars_cli, trust);
    encode_ok_response(req.id, &response)
}

pub(super) fn build_trust_status_response(
    plan: &Plan,
    grammars_cli: &GrammarsCliOverrides,
    trust: TrustLevel,
) -> TrustStatusResponse {
    let (trusted, pending_callbacks, pending_dynamic_grammars) = match trust {
        TrustLevel::Trusted => (true, Vec::new(), Vec::new()),
        TrustLevel::Untrusted => {
            let callbacks = active_callback_ids(plan, current_host_os());
            let grammars = plan
                .resolve_grammars_config(grammars_cli)
                .ok()
                .filter(|cfg| !cfg.disable_dynamic)
                .map_or_else(Vec::new, |cfg| cfg.dynamic.keys().cloned().collect());
            (false, callbacks, grammars)
        }
    };
    TrustStatusResponse {
        trusted,
        pending_callbacks,
        pending_dynamic_grammars,
        trust_command: "kiban trust".to_owned(),
    }
}

pub(super) fn build_workspace_duplicates_response(
    ctx: &ViewContext<'_>,
    params: &WorkspaceDuplicatesParams,
) -> WorkspaceDuplicatesResponse {
    let mut source_cache: BTreeMap<String, Option<String>> = BTreeMap::new();
    let raw_clusters = if ctx.duplicates_enabled {
        ctx.pool.detect_clone_clusters(ctx.plan)
    } else {
        Vec::new()
    };
    let baseline_caps = if raw_clusters.is_empty() {
        BTreeMap::new()
    } else {
        load_baseline_optional(ctx.repo_root).duplicates
    };
    let mut clusters: Vec<CloneClusterView> = raw_clusters
        .into_iter()
        .filter(|cluster| {
            baseline_caps
                .get(&cluster.identity.fingerprint)
                .is_none_or(|&cap| cluster.sites.len() > cap)
        })
        .filter_map(|cluster| {
            build_cluster_view(
                ctx.repo_root,
                ctx.pool,
                &mut source_cache,
                cluster,
                params.min_tokens,
            )
        })
        .collect();
    sort_cluster_views(&mut clusters, params.group_by);

    let total_sites = clusters.iter().map(|c| c.sites.len()).sum();
    let estimated_savings_lines = clusters.iter().map(|c| c.estimated_savings_lines).sum();
    WorkspaceDuplicatesResponse {
        warmed: ctx.pool.is_warmed(),
        clusters,
        total_sites,
        estimated_savings_lines,
    }
}

fn build_cluster_view(
    repo_root: &Path,
    pool: &WorkspacePool,
    source_cache: &mut BTreeMap<String, Option<String>>,
    cluster: CloneCluster,
    min_tokens: Option<usize>,
) -> Option<CloneClusterView> {
    let CloneCluster {
        identity,
        sites: raw_sites,
    } = cluster;
    let max_tokens = raw_sites
        .iter()
        .map(|s| s.metrics.tokens)
        .max()
        .unwrap_or(0);
    if min_tokens.is_some_and(|floor| max_tokens < floor) || raw_sites.len() < 2 {
        return None;
    }
    let max_lines = raw_sites.iter().map(|s| s.metrics.lines).max().unwrap_or(0);
    let estimated_savings_lines = max_lines.saturating_mul(raw_sites.len().saturating_sub(1));
    let mut slice_texts = Vec::with_capacity(raw_sites.len());
    let mut sites = Vec::with_capacity(raw_sites.len());
    for site in raw_sites {
        let source =
            cached_workspace_source(repo_root, pool, source_cache, &site.path).unwrap_or("");
        let slice = slice_for_site(source, &site);
        slice_texts.push(slice.to_owned());
        sites.push(build_site_view(
            repo_root,
            pool.index(),
            source,
            site,
            slice,
        ));
    }
    let similarity_percent = estimate_similarity_percent(identity.tier, &slice_texts);
    Some(CloneClusterView {
        identity,
        similarity_percent,
        max_tokens,
        max_lines,
        estimated_savings_lines,
        sites,
    })
}

fn build_site_view(
    repo_root: &Path,
    index: &WorkspaceIndex,
    source: &str,
    site: ClusterSite,
    slice: &str,
) -> CloneSiteView {
    let range = site_span_to_range(source, &site);
    let ClusterSite {
        path,
        span,
        metrics,
    } = site;
    let symbol = enclosing_symbol_name(index, &path, span.byte_start);
    let preview = first_preview_line(slice);
    let uri = path_to_uri(repo_root, &path);
    CloneSiteView {
        path,
        uri,
        range,
        lines: SiteLines::new(span.line, span.end_line),
        metrics,
        symbol,
        preview,
    }
}

pub(super) fn sort_cluster_views(clusters: &mut [CloneClusterView], group_by: DuplicateGroupBy) {
    clusters.sort_by(|a, b| match group_by {
        DuplicateGroupBy::Roi => b
            .estimated_savings_lines
            .cmp(&a.estimated_savings_lines)
            .then_with(|| b.max_tokens.cmp(&a.max_tokens))
            .then_with(|| a.identity.fingerprint.cmp(&b.identity.fingerprint)),
        DuplicateGroupBy::Tier => a
            .identity
            .tier
            .cmp(&b.identity.tier)
            .then_with(|| b.estimated_savings_lines.cmp(&a.estimated_savings_lines))
            .then_with(|| a.identity.fingerprint.cmp(&b.identity.fingerprint)),
        DuplicateGroupBy::Path => {
            let key_a = a
                .sites
                .first()
                .map_or(("", 0), |s| (s.path.as_str(), s.lines.line));
            let key_b = b
                .sites
                .first()
                .map_or(("", 0), |s| (s.path.as_str(), s.lines.line));
            key_a
                .cmp(&key_b)
                .then_with(|| a.identity.fingerprint.cmp(&b.identity.fingerprint))
        }
    });
}

fn estimate_similarity_percent(tier: u8, slices: &[String]) -> u8 {
    match tier {
        1 => 100,
        _ => match (slices.first(), slices.get(1)) {
            (Some(left), Some(right)) => token_jaccard_percent(left, right),
            _ => 90,
        },
    }
}

fn token_jaccard_percent(left: &str, right: &str) -> u8 {
    let left_tokens = split_ident_tokens(left);
    let right_tokens = split_ident_tokens(right);
    let union_count = left_tokens.union(&right_tokens).count();
    if union_count == 0 {
        return 100;
    }
    let inter_count = left_tokens.intersection(&right_tokens).count();
    let pct = inter_count.saturating_mul(100) / union_count;
    u8::try_from(pct.min(100)).unwrap_or(100)
}

fn split_ident_tokens(text: &str) -> BTreeSet<&str> {
    text.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .filter(|tok| !tok.is_empty())
        .collect()
}

pub(super) fn cached_workspace_source<'a>(
    repo_root: &Path,
    pool: &WorkspacePool,
    cache: &'a mut BTreeMap<String, Option<String>>,
    rel_path: &str,
) -> Option<&'a str> {
    if !cache.contains_key(rel_path) {
        let loaded = read_workspace_source(repo_root, pool, rel_path);
        cache.insert(rel_path.to_owned(), loaded);
    }
    cache.get(rel_path).and_then(Option::as_deref)
}

pub(super) fn read_workspace_source(
    repo_root: &Path,
    pool: &WorkspacePool,
    rel_path: &str,
) -> Option<String> {
    if let Some(indexed) = pool.indexed_source(rel_path) {
        return Some(indexed.to_owned());
    }
    let resolved = resolve_contained_file(repo_root, rel_path).ok()?;
    fs::read_to_string(resolved).ok()
}

pub(super) fn site_span_to_range(source: &str, site: &ClusterSite) -> Range {
    if site.span.byte_end > site.span.byte_start && site.span.byte_end <= source.len() {
        return Range {
            start: byte_offset_to_position(source, site.span.byte_start),
            end: byte_offset_to_position(source, site.span.byte_end),
        };
    }
    let start_line = u32::try_from(site.span.line.saturating_sub(1)).unwrap_or(0);
    let start_char = u32::try_from(site.span.column.saturating_sub(1)).unwrap_or(0);
    let end_line = u32::try_from(site.span.end_line.saturating_sub(1)).unwrap_or(start_line);
    let end_char = u32::try_from(site.span.end_column.saturating_sub(1)).unwrap_or(start_char);
    Range {
        start: Position {
            line: start_line,
            character: start_char,
        },
        end: Position {
            line: end_line,
            character: end_char,
        },
    }
}

pub(super) fn slice_for_site<'a>(source: &'a str, site: &ClusterSite) -> &'a str {
    source
        .get(site.span.byte_start..site.span.byte_end)
        .unwrap_or("")
}

pub(super) fn enclosing_symbol_name(
    index: &WorkspaceIndex,
    rel_path: &str,
    byte_start: usize,
) -> Option<String> {
    let entry = index.get_by_path(rel_path)?;
    entry
        .symbols
        .iter()
        .filter(|sym| sym.byte_start <= byte_start && byte_start < sym.byte_end)
        .min_by_key(|sym| sym.byte_end.saturating_sub(sym.byte_start))
        .map(|sym| sym.name.clone())
}

fn first_preview_line(slice: &str) -> String {
    let trimmed = slice
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut out: String = trimmed.chars().take(96).collect();
    if trimmed.chars().count() > 96 {
        out.push_str("...");
    }
    out
}

pub(super) fn decode_optional_params<T>(raw: Value) -> Result<T, String>
where
    T: Default + for<'de> Deserialize<'de>,
{
    if raw.is_null() {
        return Ok(T::default());
    }
    serde_json::from_value(raw).map_err(|err| format!("invalid params: {err}"))
}

pub(super) fn encode_ok_response<T: Serialize>(id: RequestId, value: &T) -> Response {
    match serde_json::to_value(value) {
        Ok(encoded) => Response::new_ok(id, encoded),
        Err(err) => Response::new_err(id, INTERNAL_ERROR, err.to_string()),
    }
}
