//! Handlers for `kiban search` and `kiban rewrite` powered by `kiban-stm`.

use std::{fs, path::Path};

use anyhow::{Result, anyhow};
use kiban_core::plan::{EditPlan, FileEditPlan, Plan};
use kiban_index::IndexConfig;
use kiban_stm::{
    DynamicRewriteRequest, MatchResult, StmConfig, build_edit_plan_for_file_with_registry,
    compile_template_with_registry, find_matches_with_hooks,
};
use kiban_syntax::{
    Parser,
    dynamic::{DynamicGrammarRegistry, DynamicLoadPolicy},
};
use serde::Serialize;

use crate::{
    cli::{CliOutput, RewriteArgs, SearchArgs, resolve_root, usage_error},
    commands::index_cache::{load_or_refresh_index_with_grammars, load_plan_or_default},
};

/// One file's template matches returned by `kiban search`.
#[derive(Debug, Clone, Serialize)]
pub struct SearchFileHits {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Matched spans and captures in source order.
    pub matches: Vec<MatchResult>,
}

/// Structured output returned by `kiban search`.
#[derive(Debug, Clone, Serialize)]
pub struct SearchOutcome {
    /// Target language key.
    pub lang: String,
    /// Raw template pattern.
    pub pattern: String,
    /// Number of indexed files skipped by the slab pre-filter.
    pub files_skipped_by_index: usize,
    /// Number of files walked with Tree-sitter.
    pub files_walked: usize,
    /// Per-file matches.
    pub hits: Vec<SearchFileHits>,
}

impl SearchOutcome {
    const fn new(
        lang: String,
        pattern: String,
        files_skipped_by_index: usize,
        files_walked: usize,
        hits: Vec<SearchFileHits>,
    ) -> Self {
        Self {
            lang,
            pattern,
            files_skipped_by_index,
            files_walked,
            hits,
        }
    }
}

pub(crate) fn run_search_cmd(args: SearchArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root)?;
    let grammars_cli = args.grammars.resolve_override()?;
    let grammars_cfg = plan.resolve_grammars_config(&grammars_cli)?;
    let dynamic_load =
        DynamicGrammarRegistry::load(&repo_root, &grammars_cfg, DynamicLoadPolicy::Allow);
    let registry = &dynamic_load.registry;

    let (lang, ts_lang) = registry
        .resolve_key(&args.lang)
        .ok_or_else(|| usage_error(format!("unknown language {:?}", args.lang)))?;
    let stm_cfg = resolve_stm_config(&plan, registry)?;
    let template =
        compile_template_with_registry(lang.clone(), registry, &args.pattern, &stm_cfg, &[])?;

    let (index, _warmth) = load_or_refresh_index_with_grammars(&repo_root, &plan, registry)?;
    let idx_cfg = IndexConfig::from_dynamic_registry(registry);

    let mut parser = Parser::new();
    parser
        .set_language(&ts_lang)
        .map_err(|err| anyhow!("grammar error: {err}"))?;

    let mut files_skipped_by_index = 0usize;
    let mut files_walked = 0usize;
    let mut hits = Vec::new();

    for entry in index.entries() {
        if entry.lang != lang {
            continue;
        }
        if !template.may_match_entry(entry, &idx_cfg) {
            files_skipped_by_index += 1;
            continue;
        }
        let Ok(source) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        let Some(tree) = parser.parse(&source, None) else {
            continue;
        };
        files_walked += 1;
        let report = find_matches_with_hooks(
            &template,
            &tree,
            &source,
            &stm_cfg,
            args.where_luau.as_deref(),
        )?;
        if !report.matches.is_empty() {
            hits.push(SearchFileHits {
                path: entry.path.clone(),
                matches: report.matches,
            });
        }
    }

    Ok(CliOutput::Search(Box::new(SearchOutcome::new(
        args.lang,
        args.pattern,
        files_skipped_by_index,
        files_walked,
        hits,
    ))))
}

pub(crate) fn run_rewrite_cmd(args: RewriteArgs) -> Result<CliOutput> {
    let repo_root = resolve_root(args.dir)?;
    let plan = load_plan_or_default(&repo_root)?;
    let grammars_cli = args.grammars.resolve_override()?;
    let grammars_cfg = plan.resolve_grammars_config(&grammars_cli)?;
    let dynamic_load =
        DynamicGrammarRegistry::load(&repo_root, &grammars_cfg, DynamicLoadPolicy::Allow);
    let registry = &dynamic_load.registry;

    let (lang, ts_lang) = registry
        .resolve_key(&args.lang)
        .ok_or_else(|| usage_error(format!("unknown language {:?}", args.lang)))?;
    let mut stm_cfg = resolve_stm_config(&plan, registry)?;
    if args.no_auto_parens {
        stm_cfg.auto_parenthesize = false;
    }
    let min_confidence = args.min_confidence.unwrap_or(stm_cfg.min_confidence);
    if !min_confidence.is_finite() || !(0.0..=1.0).contains(&min_confidence) {
        return Err(usage_error(format!(
            "--min-confidence must be between 0.0 and 1.0, got {min_confidence}"
        )));
    }

    let template =
        compile_template_with_registry(lang.clone(), registry, &args.pattern, &stm_cfg, &[])?;
    let (index, _warmth) = load_or_refresh_index_with_grammars(&repo_root, &plan, registry)?;
    let idx_cfg = IndexConfig::from_dynamic_registry(registry);

    let mut parser = Parser::new();
    parser
        .set_language(&ts_lang)
        .map_err(|err| anyhow!("grammar error: {err}"))?;

    let mut planned_files: Vec<FileEditPlan> = Vec::new();
    let mut min_conf = 1.0f32;

    for entry in index.entries() {
        if entry.lang != lang || !template.may_match_entry(entry, &idx_cfg) {
            continue;
        }
        let Ok(source) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        let Some(tree) = parser.parse(&source, None) else {
            continue;
        };
        let report = find_matches_with_hooks(
            &template,
            &tree,
            &source,
            &stm_cfg,
            args.where_luau.as_deref(),
        )?;
        if report.matches.is_empty() {
            continue;
        }
        let req = DynamicRewriteRequest {
            id: "kiban/rewrite",
            summary: &args.pattern,
            lang: &lang,
            file_path: Path::new(&entry.path),
            replacement_template: &args.replace,
            transform_luau: args.transform_luau.as_deref(),
        };
        let file_plan = build_edit_plan_for_file_with_registry(
            &req,
            registry,
            &source,
            &report.matches,
            &stm_cfg,
        )?;
        min_conf = min_conf.min(file_plan.confidence);
        planned_files.extend(file_plan.files);
    }

    let edit_plan = EditPlan {
        id: "kiban/rewrite".to_owned(),
        summary: format!(
            "rewrite `{}` across {} file(s)",
            args.pattern,
            planned_files.len()
        ),
        confidence: if planned_files.is_empty() { 1.0 } else { min_conf },
        files: planned_files,
        evidence: None,
    };

    if !args.dry_run && !edit_plan.files.is_empty() {
        let outcome = edit_plan.apply_atomic(&repo_root, min_confidence)?;
        if outcome.skipped_low_confidence {
            return Err(anyhow!(
                "rewrite skipped: confidence {:.2} below --min-confidence {:.2}",
                edit_plan.confidence,
                min_confidence
            ));
        }
    }

    Ok(CliOutput::EditPlan(Box::new(edit_plan)))
}

fn resolve_stm_config(plan: &Plan, registry: &DynamicGrammarRegistry) -> Result<StmConfig> {
    match plan.overrides.get("stm") {
        Some(val) => Ok(StmConfig::from_json_override_with_registry(val, registry)?),
        None => Ok(StmConfig::default()),
    }
}
