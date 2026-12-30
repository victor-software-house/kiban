//! `kiban preflight` subcommand handler.

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    fs,
    io::{self, Read as _},
    path::Path,
    time::Instant,
};

use anyhow::Result;
use kiban_core::{diagnostic::Diagnostic, plan::Plan};
use kiban_engine::engine::duplicates::DuplicateRunner;
use kiban_index::WorkspaceIndex;
use kiban_map::{
    CollisionConfig, MapConfig, PreflightConfig, PreflightQuery, SnippetCloneMatch, run_preflight,
};
use kiban_syntax::lang::Language;

use crate::{
    cli::{CliOutput, PreflightArgs, is_mcp_server_active, resolve_root, usage_error},
    commands::index_cache::{load_or_refresh_index, load_plan_or_default},
};

const MAX_CANDIDATES: usize = 64;

pub(crate) fn run_preflight_cmd(args: PreflightArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root)?;

    let map_cfg = match plan.overrides.get("map") {
        Some(val) => MapConfig::from_json_override(val)?,
        None => MapConfig::default(),
    };
    let mut col_cfg = match plan.overrides.get("collisions") {
        Some(val) => CollisionConfig::from_json_override(val)?,
        None => CollisionConfig::default(),
    };
    let mut pre_cfg = match plan.overrides.get("preflight") {
        Some(val) => PreflightConfig::from_json_override(val)?,
        None => PreflightConfig::default(),
    };

    // CLI flags beat `.kiban/init.luau` overrides and defaults.
    if let Some(min_score) = args.collision_min_score {
        col_cfg.min_score = min_score;
    }
    if args.include_tests {
        col_cfg.include_tests = true;
    }
    if let Some(max_results) = args.max_results {
        pre_cfg.max_results = max_results;
    }
    if args.no_observed_boundaries {
        pre_cfg.observed_boundaries = false;
    }
    if let Some(depth) = args.blast_radius_depth {
        pre_cfg.blast_radius_max_depth = depth;
    }

    let snippet = match args.snippet.as_deref() {
        Some("-") => {
            if is_mcp_server_active() {
                return Err(usage_error(
                    "--snippet - cannot read stdin in MCP mode; pass inline snippet text",
                ));
            }
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            Some(buf)
        }
        Some(text) => Some(text.to_owned()),
        None => None,
    };

    let started = Instant::now();
    let (index, warmth) = load_or_refresh_index(&repo_root, &plan)?;

    let target = args.target;
    let snippet_clones = match snippet.as_deref() {
        Some(code) => preview_snippet_clones_for_target(
            &repo_root,
            &plan,
            &index,
            &target,
            code,
            pre_cfg.max_results,
        ),
        None => Vec::new(),
    };

    let mut query = PreflightQuery {
        target,
        name: args.name,
        signature: None,
        snippet,
    };
    if let Some(signature) = args.signature {
        query.signature = Some(signature);
    }

    let mut report = run_preflight(
        &index,
        &query,
        &map_cfg,
        &col_cfg,
        &pre_cfg,
        warmth,
        snippet_clones,
    );
    report.elapsed_micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    Ok(CliOutput::Preflight(Box::new(report)))
}

fn preview_snippet_clones_for_target(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    target: &str,
    snippet: &str,
    max_results: usize,
) -> Vec<SnippetCloneMatch> {
    let Some((lang, runner)) = Language::from_path(Path::new(target)).and_then(|lang| {
        DuplicateRunner::from_plan_or_default(plan)
            .ok()
            .map(|runner| (lang, runner))
    }) else {
        return Vec::new();
    };

    // Maintain a bounded top-64 heap ordered so the top stores the worst
    // retained candidate (lowest shared score, alphabetically last path).
    let snippet_tokens = extract_snippet_tokens(snippet);
    let mut top_heap: BinaryHeap<(Reverse<usize>, &str)> =
        BinaryHeap::with_capacity(MAX_CANDIDATES + 1);
    for entry in index.entries() {
        if entry.lang != lang {
            continue;
        }
        let shared = if snippet_tokens.is_empty() {
            1
        } else {
            snippet_tokens
                .iter()
                .filter(|tok| {
                    entry.references.binary_search(tok).is_ok()
                        || entry.symbols.iter().any(|sym| sym.name == **tok)
                })
                .count()
        };
        let path = entry.path.as_str();
        if top_heap.len() < MAX_CANDIDATES {
            top_heap.push((Reverse(shared), path));
        } else if let Some(&(Reverse(worst_shared), worst_path)) = top_heap.peek()
            && (shared > worst_shared || (shared == worst_shared && path < worst_path))
        {
            let _ = top_heap.pop();
            top_heap.push((Reverse(shared), path));
        }
    }

    let mut ranked: Vec<(usize, &str)> = top_heap
        .into_iter()
        .map(|(Reverse(score), path)| (score, path))
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));

    let mut workspace_files = Vec::new();
    for (_, path) in ranked {
        let abs = repo_root.join(path);
        if let Ok(bytes) = fs::read(&abs) {
            workspace_files.push((path.to_owned(), lang, bytes));
        }
    }

    let diags = runner.preview_snippet_clones(repo_root, target, lang, snippet, &workspace_files);
    snippet_matches_from_diagnostics(diags, max_results)
}

pub(crate) fn snippet_matches_from_diagnostics(
    diags: Vec<Diagnostic>,
    max_results: usize,
) -> Vec<SnippetCloneMatch> {
    let mut out = Vec::new();
    for diag in diags {
        for rel in &diag.related {
            let tier = if diag.message.contains("near-miss") {
                "tier3"
            } else if diag.message.contains("gapped") {
                "tier2"
            } else {
                "tier1"
            };
            out.push(SnippetCloneMatch {
                path: rel.path.clone(),
                line: rel.span.line,
                tier: tier.to_owned(),
                canonical_hint: diag.message.clone(),
            });
            if out.len() >= max_results {
                return out;
            }
        }
    }
    out
}

fn extract_snippet_tokens(snippet: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in snippet.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if cur.len() >= 3 && !is_common_keyword(&cur) {
                tokens.push(cur.clone());
            }
            cur.clear();
        }
    }
    if cur.len() >= 3 && !is_common_keyword(&cur) {
        tokens.push(cur);
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

fn is_common_keyword(tok: &str) -> bool {
    matches!(
        tok,
        "pub"
            | "let"
            | "mut"
            | "for"
            | "while"
            | "return"
            | "else"
            | "match"
            | "struct"
            | "impl"
            | "enum"
            | "const"
            | "function"
            | "true"
            | "false"
            | "self"
            | "Self"
            | "use"
            | "mod"
            | "local"
            | "end"
            | "func"
    )
}
