//! Handler for `kiban refactor` and `kiban refactor extract-file`.
//!
//! Builds pure [`EditPlan`] diffs for clones, syntax templates, and cross-file
//! item extraction. Dry-run is the default; `--apply` writes files.

pub(crate) mod extract_file;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use kiban_arch::{ModuleGraph, StubEdgeCache};
use kiban_core::{
    cache::DuplicateFragment,
    plan::{ByteEdit, DEFAULT_FIX_MIN_CONFIDENCE, EditPlan, FileEditPlan, Plan},
};
use kiban_duplicates::{
    ClusterSite, DUPLICATES_RULE, DuplicateConfig, detect_clone_clusters, extract_fragments,
    refactor::{
        CloneSite, PlacementCandidate, RefactorConfig, RefactorOutcome, TypeOracle,
        plan_extract_refactor_with_oracle,
    },
};
use kiban_index::WorkspaceIndex;
use kiban_lsp_client::{ExecutionSurface, SurfaceMode};
use kiban_syntax::{Parser, lang::Language};
use serde::Serialize;
use serde_json::Value;

pub(crate) use self::extract_file::{ExtractFileCliOutcome, run_extract_file_cmd};
use crate::{
    cli::{
        CliOutput, DynamicGrammarArgs, RefactorArgs, RefactorSubcommand, RewriteArgs, resolve_root,
        usage_error,
    },
    commands::{
        index_cache::{load_or_refresh_index, load_plan_or_default},
        lsp_bridge::{LspTypeOracle, enrich_refactor_outcome, open_cli_bridge},
        stm::run_rewrite_cmd,
    },
};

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
    if let Some(RefactorSubcommand::ExtractFile(extract_args)) = args.subcommand {
        return run_extract_file_cmd(extract_args);
    }
    let repo_root = resolve_root(args.dir)?;

    match (args.pattern, args.replace) {
        (Some(pattern), Some(replace)) => {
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
                grammars: DynamicGrammarArgs::default(),
            });
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(usage_error(
                "`kiban refactor` requires both `--pattern` and `--replace` together",
            ));
        }
        (None, None) => {}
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
    let (index, _warmth) = load_or_refresh_index(&repo_root, &plan)?;
    let mut bridge = open_cli_bridge(&repo_root, &plan, ExecutionSurface::CliRefactor, args.lsp)?;
    let mut outcome = if bridge.mode() == SurfaceMode::Off {
        run_clone_refactor(&repo_root, &plan, Some(&index), helper_name, &cfg, None)?
    } else {
        let mut oracle = LspTypeOracle::new(&mut bridge);
        run_clone_refactor(
            &repo_root,
            &plan,
            Some(&index),
            helper_name,
            &cfg,
            Some(&mut oracle),
        )?
    };
    enrich_refactor_outcome(&repo_root, &mut bridge, &mut outcome);

    let mut applied = false;
    if args.apply
        && let Some(edit_plan) = &outcome.edit_plan
        && !edit_plan.files.is_empty()
    {
        let apply_res = edit_plan.apply_atomic(&repo_root, min_confidence)?;
        applied = !apply_res.skipped_low_confidence && apply_res.files_modified > 0;
    }

    outcome.applied = applied;
    Ok(CliOutput::Refactor(Box::new(outcome)))
}

/// Computes anti-unification refactor plans across workspace clone clusters
/// without touching disk.
pub(crate) fn run_clone_refactor(
    repo_root: &Path,
    plan: &Plan,
    cached_index: Option<&WorkspaceIndex>,
    helper_name: &str,
    cfg: &RefactorConfig,
    mut oracle: Option<&mut (dyn TypeOracle + '_)>,
) -> Result<RefactorCliOutcome> {
    let dup_cfg = resolve_duplicate_config(plan);
    let owned_index;
    let index_ref = if let Some(idx) = cached_index {
        idx
    } else {
        owned_index = load_or_refresh_index(repo_root, plan)?.0;
        &owned_index
    };
    let (sources, fragments_by_file) = collect_workspace_fragments(repo_root, index_ref, &dup_cfg);
    let fan_in = compute_file_fan_in(repo_root, index_ref);

    let file_refs: Vec<(&str, &[DuplicateFragment])> = fragments_by_file
        .iter()
        .map(|(path, frags)| (path.as_str(), frags.as_slice()))
        .collect();
    let clusters = detect_clone_clusters(&file_refs, &dup_cfg);

    let mut outcomes = Vec::new();
    let mut merged_edits: BTreeMap<PathBuf, Vec<ByteEdit>> = BTreeMap::new();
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
        let res = plan_extract_refactor_with_oracle(
            &name,
            &sites,
            &placements,
            cfg,
            oracle.as_deref_mut(),
        )?;
        if let Some(ep) = &res.edit_plan
            && merge_cluster_edits(ep, &mut merged_edits)
        {
            min_conf = min_conf.min(ep.confidence);
        }
        outcomes.push(res);
    }

    let combined_files = finalize_merged_file_plans(&sources, merged_edits)?;
    let edit_plan = (!combined_files.is_empty()).then(|| EditPlan {
        id: format!("kiban/refactor/{helper_name}"),
        summary: format!(
            "extract shared helper(s) across {} file(s)",
            combined_files.len()
        ),
        confidence: min_conf,
        files: combined_files,
        evidence: None,
    });

    Ok(RefactorCliOutcome {
        applied: false,
        outcomes,
        edit_plan,
    })
}

type SourceMap = BTreeMap<String, (Language, String)>;
type FragmentList = Vec<(String, Vec<DuplicateFragment>)>;

fn merge_cluster_edits(plan: &EditPlan, merged: &mut BTreeMap<PathBuf, Vec<ByteEdit>>) -> bool {
    for file_plan in &plan.files {
        if let Some(existing) = merged.get(&file_plan.file_path)
            && file_plan
                .edits
                .iter()
                .any(|cand| existing.iter().any(|prev| edits_conflict(prev, cand)))
        {
            return false;
        }
    }
    for file_plan in &plan.files {
        merged
            .entry(file_plan.file_path.clone())
            .or_default()
            .extend(file_plan.edits.iter().cloned());
    }
    true
}

fn edits_conflict(a: &ByteEdit, b: &ByteEdit) -> bool {
    if a.start == a.end && b.start == b.end {
        return false;
    }
    a.start < b.end && b.start < a.end
}

fn finalize_merged_file_plans(
    sources: &SourceMap,
    merged_edits: BTreeMap<PathBuf, Vec<ByteEdit>>,
) -> Result<Vec<FileEditPlan>> {
    let mut plans = Vec::with_capacity(merged_edits.len());
    for (path, edits) in merged_edits {
        let key = path.to_string_lossy();
        let Some((_, original)) = sources.get(key.as_ref()) else {
            continue;
        };
        plans.push(FileEditPlan::new(path, original, edits)?);
    }
    Ok(plans)
}

fn collect_workspace_fragments(
    repo_root: &Path,
    index: &WorkspaceIndex,
    dup_cfg: &DuplicateConfig,
) -> (SourceMap, FragmentList) {
    let mut parser = Parser::new();
    let mut sources = BTreeMap::new();
    let mut fragments_by_file = Vec::new();

    for entry in index.entries() {
        let Some(builtin) = entry.lang.as_builtin() else {
            continue;
        };
        let abs_path = repo_root.join(&entry.path);
        let Ok(text) = fs::read_to_string(&abs_path) else {
            continue;
        };
        if parser.set_language(&builtin.grammar()).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(&text, None) {
            let frags = extract_fragments(&entry.path, builtin, &tree, text.as_bytes(), dup_cfg);
            if !frags.is_empty() {
                fragments_by_file.push((entry.path.clone(), frags));
            }
        }
        sources.insert(entry.path.clone(), (builtin, text));
    }

    (sources, fragments_by_file)
}

fn compute_file_fan_in(repo_root: &Path, index: &WorkspaceIndex) -> BTreeMap<String, usize> {
    let entries: Vec<_> = index.entries().cloned().collect();
    let mut edge_cache = StubEdgeCache::default();
    let graph = ModuleGraph::build(repo_root, &entries, &mut edge_cache);

    let mut fan_in: BTreeMap<String, usize> = BTreeMap::new();
    for edge in &graph.edges {
        if let Some(target_node) = graph.nodes.get(edge.to) {
            *fan_in.entry(target_node.path.clone()).or_insert(0) += 1;
        }
    }
    fan_in
}

fn build_cluster_sites(
    cluster_sites: &[ClusterSite],
    sources: &SourceMap,
    fan_in: &BTreeMap<String, usize>,
) -> (Vec<CloneSite>, Vec<PlacementCandidate>) {
    let mut parser = Parser::new();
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
        let block_end = enclosing_block_end(&mut parser, *lang, src, byte_start, byte_end);
        sites.push(CloneSite {
            path: site.path.clone(),
            lang: *lang,
            source: src.clone(),
            byte_start,
            byte_end,
            post_region_source: src.get(byte_end..block_end).unwrap_or("").to_owned(),
        });
        placements.push(PlacementCandidate {
            path: site.path.clone(),
            fan_in: fan_in.get(&site.path).copied().unwrap_or(0),
            introduces_cycle: false,
        });
    }
    (sites, placements)
}

pub(crate) fn enclosing_block_end(
    parser: &mut Parser,
    lang: Language,
    src: &str,
    byte_start: usize,
    byte_end: usize,
) -> usize {
    let Some(tree) = parser
        .set_language(&lang.grammar())
        .ok()
        .and_then(|()| parser.parse(src, None))
    else {
        return src.len();
    };
    let mut cursor = tree
        .root_node()
        .descendant_for_byte_range(byte_start, byte_end);
    while let Some(node) = cursor {
        let is_scope = matches!(
            node.kind(),
            "block"
                | "statement_block"
                | "compound_statement"
                | "function_item"
                | "function_declaration"
                | "method_declaration"
                | "closure_expression"
                | "function_definition"
                | "chunk"
        );
        if is_scope && node.end_byte() >= byte_end {
            return node.end_byte().min(src.len());
        }
        cursor = node.parent();
    }
    src.len()
}

pub(crate) fn resolve_refactor_config(plan: &Plan) -> Result<RefactorConfig> {
    Ok(RefactorConfig::from_plan(plan)?)
}

pub(crate) fn resolve_duplicate_config(plan: &Plan) -> DuplicateConfig {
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
        .or_else(|| obj.get("min_lines"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
    {
        cfg.warn_lines = v;
    }
    cfg
}
