//! Schema definitions and symbolic dispatch for the ten `kiban mcp` tools.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    result::Result as StdResult,
};

use anyhow::{Result, anyhow};
use kiban_arch::{
    ArchConfig, AuditDiffContext, DsmOptions, EvidencePolicy, ModuleGraph, StubEdgeCache,
    build_dsm, detect_call_site_outliers, extract_call_site_bags_for_config, render_dsm_ascii,
    run_architecture_audit,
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
    engine::{CheckOptions, run_check},
    files::{FileScope, discover_files},
    task_queue::UNKNOWN_TASK_RULE,
};
use kiban_index::{FileIndexEntry, IndexConfig, IndexedSymbol, WorkspaceIndex};
use kiban_lsp_client::ExecutionSurface;
use kiban_luau::worker::{Phase2Budget, TaskResolverRequest, run_task_queue_resolvers};
use kiban_map::{
    CacheWarmth, CollisionConfig, MapConfig, MapQuery, PreflightConfig, PreflightQuery,
    build_map_report, find_all_clashes, render_map_text, render_preflight_text, run_preflight,
};
use serde::{Serialize, Serializer, ser::SerializeStruct as _};
use serde_json::{Value, json};

use super::{
    McpConfig,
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
    },
};

pub(super) fn dispatch_symbolic_tool(
    name: &str,
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
    cfg: &McpConfig,
) -> Result<(String, Value)> {
    match name {
        "kiban_check" => run_tool_check(repo_root, plan, refreshed_files, args),
        "kiban_map" => run_tool_map(plan, index, refreshed_files, args),
        "kiban_preflight" => run_tool_preflight(plan, index, refreshed_files, args),
        "kiban_symbols" => run_tool_symbols(plan, index, refreshed_files, args, cfg),
        "kiban_callers" => run_tool_callers(repo_root, plan, index, refreshed_files, args, cfg),
        "kiban_architecture" => {
            run_tool_architecture(repo_root, plan, index, refreshed_files, args)
        }
        "kiban_refactor" => run_tool_refactor(repo_root, plan, index, refreshed_files, args),
        "kiban_extract_file" => run_tool_extract_file(repo_root, plan, refreshed_files, args),
        "kiban_organize_imports" => {
            run_tool_organize_imports(repo_root, plan, index, refreshed_files, args)
        }
        "kiban_rename" => run_tool_rename(repo_root, plan, refreshed_files, args),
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

fn run_tool_preflight(
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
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
    let report = run_preflight(
        index,
        &query,
        &map_cfg,
        &col_cfg,
        &pre_cfg,
        CacheWarmth::Warm,
        Vec::new(),
    );
    let text = render_preflight_text(&report);
    let structured = json!({
        "refreshed_files": refreshed_files,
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

#[derive(Debug, Serialize)]
struct CallerHit {
    path: String,
    line: usize,
    snippet: String,
}

fn run_tool_callers(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
    cfg: &McpConfig,
) -> Result<(String, Value)> {
    let target_path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_callers` requires `path`"))?;
    let raw_symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_callers` requires `symbol`"))?;
    let max_tokens = usize_arg(args, "max_tokens")
        .filter(|&v| v > 0)
        .unwrap_or(cfg.default_page_tokens);
    let cursor = usize_arg(args, "cursor").unwrap_or(0);

    let (container_hint, member_name) = split_symbolic_member(raw_symbol);
    let definition = index.get_by_path(target_path).and_then(|entry| {
        entry
            .symbols
            .iter()
            .find(|sym| {
                sym.name == member_name
                    && container_hint.is_none_or(|hint| sym.container.as_deref() == Some(hint))
            })
            .or_else(|| entry.symbols.iter().find(|sym| sym.name == member_name))
            .map(|sym| {
                json!({
                    "path": entry.path,
                    "symbol": sym.name,
                    "container": sym.container,
                    "line": sym.line,
                    "is_exported": sym.is_public
                })
            })
    });

    let all_callers = collect_caller_hits(
        repo_root,
        index,
        target_path,
        member_name,
        definition
            .as_ref()
            .and_then(|d| d.get("line").and_then(Value::as_u64)),
    );

    // Token-based paging (4 chars ~= 1 token).
    let char_budget = max_tokens.saturating_mul(4);
    let mut page = Vec::new();
    let mut used_chars = 0usize;
    let mut next_cursor: Option<usize> = None;
    for (idx, hit) in all_callers.iter().enumerate().skip(cursor) {
        let cost = hit.path.len() + hit.snippet.len() + 24;
        if used_chars + cost > char_budget && !page.is_empty() {
            next_cursor = Some(idx);
            break;
        }
        used_chars += cost;
        page.push(hit);
    }

    let drift_cfg = ArchConfig::from_plan(plan).map_or_default(|c| c.drift);
    let outliers = if drift_cfg.enabled {
        let relevant_entries =
            collect_drift_neighborhood_entries(index, member_name, drift_cfg.transitive_guard_hops);
        let bags: Vec<_> =
            extract_call_site_bags_for_config(repo_root, &relevant_entries, &drift_cfg)
                .into_iter()
                .filter(|bag| bag.symbol == member_name)
                .collect();
        detect_call_site_outliers(&bags, &drift_cfg)
    } else {
        Vec::new()
    };

    let text = format!(
        "callers for {target_path}::{raw_symbol}: {} total, {} on page, {} outlier(s){}\n",
        all_callers.len(),
        page.len(),
        outliers.len(),
        next_cursor.map_or_else(String::new, |c| format!(" (next_cursor={c})"))
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "path": target_path,
        "symbol": raw_symbol,
        "resolved_member": member_name,
        "definition": definition,
        "total_callers": all_callers.len(),
        "callers": page,
        "outliers": outliers,
        "next_cursor": next_cursor
    });
    Ok((text, structured))
}

fn collect_drift_neighborhood_entries(
    index: &WorkspaceIndex,
    member_name: &str,
    max_hops: usize,
) -> Vec<FileIndexEntry> {
    let entries: Vec<&FileIndexEntry> = index.entries().collect();
    let mut definers_by_symbol: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut visited = BTreeSet::new();
    let mut frontier = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        for sym in &entry.symbols {
            definers_by_symbol
                .entry(sym.name.as_str())
                .or_default()
                .push(idx);
        }
        if entry.references.iter().any(|r| r == member_name) && visited.insert(idx) {
            frontier.push(idx);
        }
    }
    for _ in 0..max_hops {
        if frontier.is_empty() {
            break;
        }
        let mut next_frontier = Vec::new();
        for idx in frontier {
            let Some(entry) = entries.get(idx) else {
                continue;
            };
            for callee in &entry.references {
                let Some(def_indices) = definers_by_symbol.get(callee.as_str()) else {
                    continue;
                };
                for &def_idx in def_indices {
                    if visited.insert(def_idx) {
                        next_frontier.push(def_idx);
                    }
                }
            }
        }
        frontier = next_frontier;
    }
    visited
        .into_iter()
        .filter_map(|idx| entries.get(idx).copied().cloned())
        .collect()
}

fn run_tool_architecture(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    refreshed_files: usize,
    args: &Value,
) -> Result<(String, Value)> {
    let entries: Vec<_> = index.entries().cloned().collect();
    let mut cache = StubEdgeCache::default();
    let want_dsm = args.get("dsm").and_then(Value::as_bool).unwrap_or(false);
    if want_dsm {
        let graph = ModuleGraph::build(repo_root, &entries, &mut cache);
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
    let mut report = run_architecture_audit(
        repo_root, &entries, &md_paths, &arch_cfg, &mut cache, &diff_ctx, policy,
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

fn collect_caller_hits(
    repo_root: &Path,
    index: &WorkspaceIndex,
    target_path: &str,
    member_name: &str,
    def_line: Option<u64>,
) -> Vec<CallerHit> {
    let mut hits = Vec::new();
    for entry in index.entries() {
        if entry
            .references
            .binary_search(&member_name.to_owned())
            .is_err()
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            if contains_ident(line, member_name) {
                let line_no = idx + 1;
                if entry.path == target_path && def_line == u64::try_from(line_no).ok() {
                    continue;
                }
                hits.push(CallerHit {
                    path: entry.path.clone(),
                    line: line_no,
                    snippet: line.trim().to_owned(),
                });
            }
        }
    }
    hits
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

fn split_symbolic_member(raw: &str) -> (Option<&str>, &str) {
    raw.rsplit_once('.')
        .or_else(|| raw.rsplit_once("::"))
        .map_or((None, raw), |(container, member)| (Some(container), member))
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

fn contains_ident(text: &str, ident: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| tok == ident)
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
