//! Tool handlers for `kiban mcp`.

use std::{path::Path, result::Result as StdResult};

use anyhow::{Result, anyhow};
use kiban_arch::{
    ArchConfig, AuditArtifactContext, AuditDiffContext, DsmOptions, EvidencePolicy, build_dsm,
    render_dsm_ascii, run_architecture_audit_with_graph,
};
use kiban_core::{
    cache::CacheMode,
    pack::CompositePackSource,
    plan::{
        ArtifactsCliOverrides, CompilerJsonSpec, DynamicGrammarMode, GrammarsCliOverrides,
        HistoryCliOverrides, Plan, ResolvedTaskRow,
    },
    trust::{TrustLevel, TrustStore, default_trust_file},
};
use kiban_engine::{
    checks::Selector,
    duplicates::DuplicateRunner,
    engine::{CheckOptions, run_check},
    files::{FileScope, discover_files},
    task_queue::UNKNOWN_TASK_RULE,
};
use kiban_index::{IndexConfig, IndexedSymbol, WorkspaceIndex};
use kiban_lsp_client::ExecutionSurface;
use kiban_luau::worker::{Phase2Budget, TaskResolverRequest, run_task_queue_resolvers};
use kiban_map::{
    CacheWarmth, CollisionConfig, MapConfig, MapQuery, PreflightConfig, PreflightQuery,
    build_map_report, find_all_clashes, render_map_text, render_preflight_text, run_preflight,
};
use kiban_syntax::lang::Language;
use serde::{Serialize, Serializer, ser::SerializeStruct as _};
use serde_json::{Value, json};

use super::{
    McpConfig,
    cache::{WorkspaceCacheStore, WorkspaceSnapshot},
    callers::{DriftCallSiteCache, run_tool_callers},
    refactor_tools::{
        open_mcp_lsp_bridge, run_tool_extract_file, run_tool_organize_imports, run_tool_refactor,
        run_tool_rename,
    },
};
use crate::{
    cli::{LspBridgeArgs, formats::render_ai_diagnostics},
    commands::{
        arch::{ArchCheckOptions, CheckDiffTarget, run_arch_for_check},
        lsp_bridge::{enrich_arch_report, enrich_check_report},
        preflight::snippet_matches_from_diagnostics,
    },
};

pub(super) struct ToolDispatchContext<'a> {
    pub(super) repo_root: &'a Path,
    pub(super) snapshot: &'a WorkspaceSnapshot,
    pub(super) cache: &'a WorkspaceCacheStore,
    pub(super) call_cache: &'a DriftCallSiteCache,
    pub(super) config: &'a McpConfig,
}

pub(super) fn dispatch_symbolic_tool(
    name: &str,
    args: &Value,
    ctx: &ToolDispatchContext<'_>,
) -> Result<(String, Value)> {
    let plan = &ctx.snapshot.plan;
    let index = &ctx.snapshot.corpus.index;
    let refreshed = ctx.snapshot.refreshed_files;
    match name {
        "kiban_check" => run_tool_check(ctx.repo_root, plan, refreshed, args),
        "kiban_map" => run_tool_map(plan, index, refreshed, args),
        "kiban_preflight" => run_tool_preflight(ctx, args),
        "kiban_symbols" => run_tool_symbols(plan, index, refreshed, args, ctx.config),
        "kiban_callers" => run_tool_callers(
            ctx.repo_root,
            plan,
            index,
            ctx.call_cache,
            refreshed,
            args,
            ctx.config,
        ),
        "kiban_architecture" => run_tool_architecture(ctx, args),
        "kiban_refactor" => run_tool_refactor(ctx.repo_root, plan, index, refreshed, args),
        "kiban_extract_file" => run_tool_extract_file(ctx.repo_root, plan, refreshed, args),
        "kiban_organize_imports" => {
            run_tool_organize_imports(ctx.repo_root, plan, index, refreshed, args)
        }
        "kiban_rename" => run_tool_rename(ctx.repo_root, plan, refreshed, args),
        _ => Err(anyhow!("unknown tool {name:?}")),
    }
}

pub(super) fn mcp_workspace_trust(repo_root: &Path) -> TrustLevel {
    default_trust_file()
        .as_deref()
        .map_or_else(TrustStore::new, TrustStore::load)
        .level_for(repo_root)
}

fn run_tool_check(
    repo_root: &Path,
    plan: &Plan,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    let changed = args
        .get("changed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let baseline_from_ref = args
        .get("baseline_from_ref")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let selectors: Vec<Selector> = args
        .get("selectors")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(Selector::parse)
                .collect()
        });

    let scope = if changed {
        FileScope::Changed {
            base_branch: plan.repo.default_branch.clone(),
        }
    } else {
        FileScope::All
    };
    let trust = mcp_workspace_trust(repo_root);
    let (extra_task_rows, resolver_blocked) = match resolve_mcp_task_rows(repo_root, plan, trust) {
        McpTaskRows::Complete(rows) => (rows, false),
        McpTaskRows::ResolverBlocked => (Vec::new(), true),
    };
    let grammars = GrammarsCliOverrides {
        mode: match trust {
            TrustLevel::Trusted => DynamicGrammarMode::Inherit,
            TrustLevel::Untrusted => DynamicGrammarMode::Disabled,
        },
        ..GrammarsCliOverrides::default()
    };
    let scip = string_vec_arg(args, "scip");
    let compiler_json: Vec<CompilerJsonSpec> = string_vec_arg(args, "compiler_json")
        .iter()
        .map(|raw| CompilerJsonSpec::parse_cli_arg(raw))
        .collect::<StdResult<_, _>>()?;
    let artifacts =
        (!scip.is_empty() || !compiler_json.is_empty()).then(|| ArtifactsCliOverrides {
            scip,
            compiler_json,
            ..ArtifactsCliOverrides::default()
        });
    let options = CheckOptions {
        scope,
        cache_mode: CacheMode::Disabled,
        selectors: selectors.clone(),
        extra_task_rows,
        grammars,
        artifacts_override: artifacts.clone(),
        baseline_from_ref: baseline_from_ref.clone(),
        ..CheckOptions::default()
    };

    let mut report = run_check(repo_root, plan, &options)?;
    if resolver_blocked {
        report
            .diagnostics
            .retain(|diag| diag.rule_id != UNKNOWN_TASK_RULE);
    }
    let diff_target = baseline_from_ref
        .as_deref()
        .map_or(CheckDiffTarget::None, CheckDiffTarget::GitRef);
    let preloaded_artifacts = report.loaded_artifacts.take();
    let arch_opts = ArchCheckOptions {
        diff_target,
        history: HistoryCliOverrides::default(),
        artifacts_override: artifacts.as_ref(),
        preloaded_artifacts: preloaded_artifacts.as_deref(),
        evidence_policy: EvidencePolicy::FromConfig,
    };
    run_arch_for_check(repo_root, plan, &selectors, &arch_opts, &mut report)?;
    report.loaded_artifacts = preloaded_artifacts;

    let want_lsp = args.get("lsp").and_then(Value::as_bool).unwrap_or(false);
    if want_lsp && trust == TrustLevel::Trusted {
        let flags = LspBridgeArgs {
            lsp: true,
            deep: false,
            no_lsp: false,
        };
        enrich_check_report(repo_root, plan, flags, &mut report)?;
    }

    let text = render_ai_diagnostics(&report.diagnostics, 3_200);
    let structured = json!({
        "refreshed_files": refreshed_files,
        "diagnostics": report.diagnostics,
        "files_scanned": report.files_scanned,
        "has_errors": report.has_errors()
    });
    Ok((text, structured))
}

fn run_tool_map(
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    let map_cfg = match plan.overrides.get("map") {
        Some(val) => MapConfig::from_json_override(val)?,
        None => MapConfig::default(),
    };
    let col_cfg = match plan.overrides.get("collisions") {
        Some(val) => CollisionConfig::from_json_override(val)?,
        None => CollisionConfig::default(),
    };
    let tokens = usize_arg(args, "tokens");
    let query = MapQuery {
        tokens,
        focus: string_vec_arg(args, "focus"),
        mentioned: string_vec_arg(args, "mention"),
        file_context: args
            .get("file_context")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        module_api: args
            .get("module_api")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        include_hotspots: !args
            .get("no_hotspots")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    };
    let report = build_map_report(index, &map_cfg, &col_cfg, &query);
    let text = render_map_text(&report);
    let structured = json!({
        "refreshed_files": refreshed_files,
        "report": report
    });
    Ok((text, structured))
}

fn run_tool_preflight(ctx: &ToolDispatchContext<'_>, args: &Value) -> Result<(String, Value)> {
    let plan = &ctx.snapshot.plan;
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_preflight` requires `target`"))?;
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_preflight` requires `name`"))?;
    let map_cfg = match plan.overrides.get("map") {
        Some(val) => MapConfig::from_json_override(val)?,
        None => MapConfig::default(),
    };
    let col_cfg = match plan.overrides.get("collisions") {
        Some(val) => CollisionConfig::from_json_override(val)?,
        None => CollisionConfig::default(),
    };
    let mut pre_cfg = match plan.overrides.get("preflight") {
        Some(val) => PreflightConfig::from_json_override(val)?,
        None => PreflightConfig::default(),
    };
    if let Some(max_res) = usize_arg(args, "max_results") {
        pre_cfg.max_results = max_res;
    }
    let query = PreflightQuery {
        target: target.to_owned(),
        name: name.to_owned(),
        signature: args
            .get("signature")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        snippet: args
            .get("snippet")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    };
    let snippet_clones = query
        .snippet
        .as_deref()
        .and_then(|code| {
            Language::from_path(Path::new(&query.target)).and_then(|lang| {
                DuplicateRunner::from_plan_or_default(plan)
                    .ok()
                    .map(|runner| {
                        let diags = runner.preview_snippet_clones_from_fragments(
                            ctx.repo_root,
                            &query.target,
                            lang,
                            code,
                            &ctx.snapshot.corpus.fragments,
                        );
                        snippet_matches_from_diagnostics(diags, pre_cfg.max_results)
                    })
            })
        })
        .unwrap_or_default();
    let report = run_preflight(
        &ctx.snapshot.corpus.index,
        &query,
        &map_cfg,
        &col_cfg,
        &pre_cfg,
        CacheWarmth::Warm,
        snippet_clones,
    );
    let text = render_preflight_text(&report);
    let structured = json!({
        "refreshed_files": ctx.snapshot.refreshed_files,
        "report": report
    });
    Ok((text, structured))
}

#[derive(Debug)]
struct SymbolMatch<'a> {
    path: &'a str,
    symbol: &'a IndexedSymbol,
}

impl Serialize for SymbolMatch<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> StdResult<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("SymbolMatch", 5)?;
        state.serialize_field("path", self.path)?;
        state.serialize_field("name", &self.symbol.name)?;
        state.serialize_field("container", &self.symbol.container)?;
        state.serialize_field("line", &self.symbol.line)?;
        state.serialize_field("is_exported", &self.symbol.is_public)?;
        state.end()
    }
}

fn run_tool_symbols(
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
    cfg: &McpConfig,
) -> Result<(String, Value)> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_symbols` requires `query`"))?;
    let max_results = usize_arg(args, "max_results").unwrap_or(cfg.max_search_results);
    let max_edits = usize_arg(args, "max_edits").unwrap_or(1);

    let idx_cfg = IndexConfig::default();
    let candidates = index.candidate_files_for_query(query, max_edits, &idx_cfg);
    let query_lower = query.to_ascii_lowercase();
    let mut matches = Vec::new();

    for path in candidates {
        let Some(entry) = index.get_by_path(path) else {
            continue;
        };
        for sym in &entry.symbols {
            let name_lower = sym.name.to_ascii_lowercase();
            if name_lower.contains(&query_lower)
                || camel_subsequence(&query_lower, &sym.name)
                || (max_edits > 0 && edit_distance_le(&query_lower, &name_lower, max_edits))
            {
                matches.push(SymbolMatch {
                    path: entry.path.as_str(),
                    symbol: sym,
                });
            }
        }
    }
    matches.sort_by(|a, b| {
        a.symbol
            .name
            .cmp(&b.symbol.name)
            .then_with(|| a.path.cmp(b.path))
    });
    matches.truncate(max_results);

    let col_cfg = match plan.overrides.get("collisions") {
        Some(val) => CollisionConfig::from_json_override(val)?,
        None => CollisionConfig::default(),
    };
    let collisions = find_all_clashes(index, &col_cfg, max_results);

    let text = format!(
        "symbols matching {query:?}: {} match(es), {} cross-module stem group(s)\n",
        matches.len(),
        collisions.len()
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "query": query,
        "matches": matches,
        "duplicate_stems": collisions
    });
    Ok((text, structured))
}

fn run_tool_architecture(ctx: &ToolDispatchContext<'_>, args: &Value) -> Result<(String, Value)> {
    let repo_root = ctx.repo_root;
    let plan = &ctx.snapshot.plan;
    let index = &ctx.snapshot.corpus.index;
    let refreshed_files = ctx.snapshot.refreshed_files;
    let graph = ctx.cache.module_graph(repo_root, &ctx.snapshot.corpus);
    let want_dsm = args.get("dsm").and_then(Value::as_bool).unwrap_or(false);
    if want_dsm {
        let opts = DsmOptions {
            depth: usize_arg(args, "depth").unwrap_or(2),
            focus: args
                .get("focus")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            cycles_only: args
                .get("cycles_only")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let matrix = build_dsm(&graph, &opts);
        let ascii = render_dsm_ascii(&matrix);
        return Ok((
            ascii,
            json!({
                "refreshed_files": refreshed_files,
                "dsm": matrix
            }),
        ));
    }

    let mut graph = (*graph).clone();

    let entries: Vec<_> = index.entries().cloned().collect();
    let arch_cfg = ArchConfig::from_plan(plan)?;
    let md_paths: Vec<String> = discover_files(repo_root, &plan.repo.generated, &FileScope::All)?
        .into_iter()
        .filter(|f| {
            Path::new(&f.display_path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .map(|f| f.display_path)
        .collect();
    let diff_ctx = AuditDiffContext::default();
    let policy = if args
        .get("require_evidence")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        EvidencePolicy::RequireStrict
    } else {
        EvidencePolicy::FromConfig
    };
    let mut report = run_architecture_audit_with_graph(
        repo_root,
        &entries,
        &md_paths,
        &arch_cfg,
        &mut graph,
        &diff_ctx,
        &AuditArtifactContext::default(),
        policy,
    )?;
    let want_lsp = args.get("lsp").and_then(Value::as_bool).unwrap_or(false);
    if want_lsp
        && let Some(mut bridge) =
            open_mcp_lsp_bridge(repo_root, plan, ExecutionSurface::McpSession)?
    {
        enrich_arch_report(repo_root, &mut bridge, &mut report, &entries);
    }
    let text = render_ai_diagnostics(&report.diagnostics, 3_200);
    let structured = json!({
        "refreshed_files": refreshed_files,
        "report": report
    });
    Ok((text, structured))
}

enum McpTaskRows {
    Complete(Vec<ResolvedTaskRow>),
    ResolverBlocked,
}

fn resolve_mcp_task_rows(repo_root: &Path, plan: &Plan, trust: TrustLevel) -> McpTaskRows {
    match (
        plan.task_queue.is_enabled() && plan.task_queue.has_resolver,
        trust,
    ) {
        (false, _) => McpTaskRows::Complete(Vec::new()),
        (true, TrustLevel::Untrusted) => McpTaskRows::ResolverBlocked,
        (true, TrustLevel::Trusted) => {
            let pack_source = CompositePackSource::for_repo(repo_root);
            let sources = plan.task_queue.effective_sources();
            run_task_queue_resolvers(&TaskResolverRequest {
                repo_root,
                plan,
                pack_source: &pack_source,
                sources: &sources,
                budget: Phase2Budget::default(),
            })
            .map_or(McpTaskRows::ResolverBlocked, McpTaskRows::Complete)
        }
    }
}

pub(super) fn usize_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
}

pub(super) fn string_vec_arg(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
}

fn camel_subsequence(query_lower: &str, candidate: &str) -> bool {
    let mut q_chars = query_lower.chars().peekable();
    for ch in candidate.chars() {
        if q_chars.peek() == Some(&ch.to_ascii_lowercase()) {
            let _ = q_chars.next();
        }
    }
    q_chars.peek().is_none()
}

fn edit_distance_le(a: &str, b: &str, max_edits: usize) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.len().abs_diff(b_bytes.len()) > max_edits {
        return false;
    }
    let mut prev: Vec<usize> = (0..=b_bytes.len()).collect();
    let mut curr = vec![0usize; b_bytes.len() + 1];
    for (i, &ca) in a_bytes.iter().enumerate() {
        if let Some(first) = curr.first_mut() {
            *first = i + 1;
        }
        let mut row_min = i + 1;
        for (j, &cb) in b_bytes.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let del = prev
                .get(j + 1)
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(1);
            let ins = curr.get(j).copied().unwrap_or(usize::MAX).saturating_add(1);
            let sub = prev
                .get(j)
                .copied()
                .unwrap_or(usize::MAX)
                .saturating_add(cost);
            let best = del.min(ins).min(sub);
            if let Some(slot) = curr.get_mut(j + 1) {
                *slot = best;
            }
            row_min = row_min.min(best);
        }
        if row_min > max_edits {
            return false;
        }
        prev.clone_from(&curr);
    }
    prev.last().copied().unwrap_or(usize::MAX) <= max_edits
}
