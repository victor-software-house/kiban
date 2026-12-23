//! `kiban preflight` subcommand handler.

use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

use anyhow::Result;
use kiban_core::plan::Plan;
use kiban_engine::engine::duplicates::DuplicateRunner;
use kiban_index::WorkspaceIndex;
use kiban_map::{
    CollisionConfig, MapConfig, PreflightConfig, PreflightQuery, SnippetCloneMatch, run_preflight,
};
use kiban_syntax::lang::Language;

use crate::cli::{CliOutput, PreflightArgs, resolve_root};
use crate::commands::index_cache::{load_or_refresh_index, load_plan_or_default};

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
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            Some(buf)
        }
        Some(text) => Some(text.to_owned()),
        None => None,
    };

    let (index, warmth) = load_or_refresh_index(&repo_root, &plan)?;

    let snippet_clones = match snippet.as_deref() {
        Some(code) => preview_snippet_clones_for_target(
            &repo_root,
            &plan,
            &index,
            &args.target,
            code,
            pre_cfg.max_results,
        ),
        None => Vec::new(),
    };

    let query = PreflightQuery {
        target: args.target,
        name: args.name,
        signature: args.signature,
        snippet,
    };

    let report = run_preflight(
        &index,
        &query,
        &map_cfg,
        &col_cfg,
        &pre_cfg,
        warmth,
        snippet_clones,
    );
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
    let Some(lang) = Language::from_path(Path::new(target)) else {
        return Vec::new();
    };
    let Ok(runner) = DuplicateRunner::from_plan_or_default(plan) else {
        return Vec::new();
    };

    // Only read same-language files from disk when a snippet is explicitly
    // provided for clone preview.
    let mut workspace_files = Vec::new();
    for entry in index.entries() {
        if entry.lang != lang {
            continue;
        }
        let abs = repo_root.join(&entry.path);
        if let Ok(bytes) = fs::read(&abs) {
            workspace_files.push((entry.path.clone(), entry.lang, bytes));
        }
    }

    let diags = runner.preview_snippet_clones(repo_root, target, lang, snippet, &workspace_files);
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
