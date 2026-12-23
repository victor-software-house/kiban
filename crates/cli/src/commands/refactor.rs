//! Handler for `kiban refactor`.
//!
//! Builds pure [`EditPlan`] diffs for clones and syntax templates. Dry-run is
//! the default; `--apply` writes files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::Result;
use kiban_arch::{ModuleGraph, StubEdgeCache};
use kiban_core::cache::DuplicateFragment;
use kiban_core::plan::{DEFAULT_FIX_MIN_CONFIDENCE, EditPlan, Plan};
use kiban_duplicates::refactor::{
    CloneSite, PlacementCandidate, RefactorConfig, RefactorOutcome, plan_extract_refactor,
};
use kiban_duplicates::{
    DUPLICATES_RULE, DuplicateConfig, detect_clone_clusters, extract_fragments,
};
use kiban_engine::files::{FileScope, discover_files};
use kiban_engine::ignore_eval::filter_ignored_paths;
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;
use serde::Serialize;
use serde_json::Value;

use crate::cli::{CliOutput, RefactorArgs, RewriteArgs, resolve_root, usage_error};
use crate::commands::index_cache::{load_or_refresh_index, load_plan_or_default};
use crate::commands::stm::run_rewrite_cmd;

/// Structured output returned by `kiban refactor`.
#[derive(Debug, Clone, Serialize)]
pub struct RefactorCliOutcome {
    /// True when edits were written to disk (`--apply`).
    pub applied: bool,
    /// Per-cluster anti-unification outcomes (applicable or rejected).
    pub outcomes: Vec<RefactorOutcome>,
    /// Combined [`EditPlan`] ready to preview or apply.
    pub edit_plan: Option<EditPlan>,
}

pub(crate) fn run_refactor_cmd(args: RefactorArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;

    if let (Some(pattern), Some(replace)) = (args.pattern, args.replace) {
        let lang = args.lang.ok_or_else(|| {
            usage_error("`kiban refactor --pattern ... --replace ...` requires `--lang <lang>`")
        })?;
        return run_rewrite_cmd(RewriteArgs {
            dir: Some(repo_root),
            lang,
            pattern,
            replace,
            where_luau: None,
            transform_luau: None,
            dry_run: !args.apply,
            min_confidence: args.min_confidence,
            no_auto_parens: false,
        });
    }

    let plan = load_plan_or_default(&repo_root)?;
    let mut cfg = resolve_refactor_config(&plan)?;
    if let Some(mult) = args.roi_multiplier {
        cfg.roi_multiplier = mult;
    }
    if let Some(cap) = args.max_total_params {
        cfg.max_total_params = cap;
    }
    if let Some(cap) = args.max_divergence_params {
        cfg.max_divergence_params = cap;
    }

    let helper_name = args
        .helper_name
        .as_deref()
        .unwrap_or("extracted_shared_helper");
    let min_confidence = args.min_confidence.unwrap_or(DEFAULT_FIX_MIN_CONFIDENCE);
    let outcome = run_clone_refactor(&repo_root, &plan, helper_name, &cfg)?;

    let mut applied = false;
    if args.apply
        && let Some(edit_plan) = &outcome.edit_plan
        && !edit_plan.files.is_empty()
    {
        let _ = edit_plan.apply_atomic(&repo_root, min_confidence)?;
        applied = true;
    }

    Ok(CliOutput::Refactor(Box::new(RefactorCliOutcome {
        applied,
        outcomes: outcome.outcomes,
        edit_plan: outcome.edit_plan,
    })))
}

/// Computes anti-unification refactor plans across workspace clone clusters
/// without touching disk.
pub(crate) fn run_clone_refactor(
    repo_root: &Path,
    plan: &Plan,
    helper_name: &str,
    cfg: &RefactorConfig,
) -> Result<RefactorCliOutcome> {
    let dup_cfg = resolve_duplicate_config(plan);
    let (sources, fragments_by_file) = collect_workspace_fragments(repo_root, plan, &dup_cfg)?;
    let fan_in = compute_file_fan_in(repo_root, plan)?;

    let file_refs: Vec<(&str, &[DuplicateFragment])> = fragments_by_file
        .iter()
        .map(|(path, frags)| (path.as_str(), frags.as_slice()))
        .collect();
    let clusters = detect_clone_clusters(&file_refs, &dup_cfg);

    let mut outcomes = Vec::new();
    let mut combined_files = Vec::new();
    let mut min_conf = 1.0f32;

    for (cluster_idx, cluster) in clusters.iter().enumerate() {
        let (sites, placements) = build_cluster_sites(&cluster.sites, &sources, &fan_in);
        if sites.len() < 2 {
            continue;
        }
        let name = if cluster_idx == 0 {
            helper_name.to_owned()
        } else {
            format!("{helper_name}_{cluster_idx}")
        };
        let res = plan_extract_refactor(&name, &sites, &placements, cfg)?;
        if let Some(ep) = &res.edit_plan {
            min_conf = min_conf.min(ep.confidence);
            combined_files.extend(ep.files.clone());
        }
        outcomes.push(res);
    }

    let edit_plan = (!combined_files.is_empty()).then(|| EditPlan {
        id: format!("kiban/refactor/{helper_name}"),
        summary: format!(
            "extract shared helper(s) across {} file(s)",
            combined_files.len()
        ),
        confidence: min_conf,
        files: combined_files,
    });

    Ok(RefactorCliOutcome {
        applied: false,
        outcomes,
        edit_plan,
    })
}

type SourceMap = BTreeMap<String, (Language, String)>;
type FragmentList = Vec<(String, Vec<DuplicateFragment>)>;

fn collect_workspace_fragments(
    repo_root: &Path,
    plan: &Plan,
    dup_cfg: &DuplicateConfig,
) -> Result<(SourceMap, FragmentList)> {
    let discovered = discover_files(repo_root, &plan.repo.generated, &FileScope::All)?;
    let rel_paths: Vec<String> = discovered.iter().map(|f| f.display_path.clone()).collect();
    let (ignored_flags, _audit) = filter_ignored_paths(&rel_paths, &plan.ignore)?;

    let mut parser = Parser::new();
    let mut sources = BTreeMap::new();
    let mut fragments_by_file = Vec::new();

    for (file, ignored) in discovered.into_iter().zip(ignored_flags) {
        if ignored {
            continue;
        }
        let Some(lang) = Language::from_path(&file.path) else {
            continue;
        };
        let Ok(text) = fs::read_to_string(&file.path) else {
            continue;
        };
        if parser.set_language(&lang.grammar()).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(&text, None) {
            let frags =
                extract_fragments(&file.display_path, lang, &tree, text.as_bytes(), dup_cfg);
            if !frags.is_empty() {
                fragments_by_file.push((file.display_path.clone(), frags));
            }
        }
        sources.insert(file.display_path, (lang, text));
    }

    Ok((sources, fragments_by_file))
}

fn compute_file_fan_in(repo_root: &Path, plan: &Plan) -> Result<BTreeMap<String, usize>> {
    let (index, _warmth) = load_or_refresh_index(repo_root, plan)?;
    let entries: Vec<_> = index.entries().cloned().collect();
    let mut edge_cache = StubEdgeCache::default();
    let graph = ModuleGraph::build(repo_root, &entries, &mut edge_cache);

    let mut fan_in: BTreeMap<String, usize> = BTreeMap::new();
    for edge in &graph.edges {
        if let Some(target_node) = graph.nodes.get(edge.to) {
            *fan_in.entry(target_node.path.clone()).or_insert(0) += 1;
        }
    }
    Ok(fan_in)
}

fn build_cluster_sites(
    cluster_sites: &[kiban_duplicates::ClusterSite],
    sources: &SourceMap,
    fan_in: &BTreeMap<String, usize>,
) -> (Vec<CloneSite>, Vec<PlacementCandidate>) {
    let mut sites = Vec::new();
    let mut placements = Vec::new();
    for site in cluster_sites {
        let Some((lang, src)) = sources.get(&site.path) else {
            continue;
        };
        let byte_start = site.span.byte_start;
        let byte_end = site.span.byte_end;
        if byte_start >= byte_end || byte_end > src.len() {
            continue;
        }
        sites.push(CloneSite {
            path: site.path.clone(),
            lang: *lang,
            source: src.clone(),
            byte_start,
            byte_end,
            post_region_source: src.get(byte_end..).unwrap_or("").to_owned(),
        });
        placements.push(PlacementCandidate {
            path: site.path.clone(),
            fan_in: fan_in.get(&site.path).copied().unwrap_or(0),
            introduces_cycle: false,
        });
    }
    (sites, placements)
}

pub(crate) fn resolve_refactor_config(plan: &Plan) -> Result<RefactorConfig> {
    Ok(RefactorConfig::from_plan(plan)?)
}

fn resolve_duplicate_config(plan: &Plan) -> DuplicateConfig {
    let raw = plan
        .overrides
        .get(DUPLICATES_RULE)
        .or_else(|| plan.overrides.get("duplicates"));
    let Some(obj) = raw.and_then(Value::as_object) else {
        return DuplicateConfig::default();
    };
    let mut cfg = DuplicateConfig::default();
    if let Some(v) = obj
        .get("warn_tokens")
        .or_else(|| obj.get("min_tokens"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
    {
        cfg.warn_tokens = v;
    }
    if let Some(v) = obj
        .get("warn_lines")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
    {
        cfg.warn_lines = v;
    }
    cfg
}
