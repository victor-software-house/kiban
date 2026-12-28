//! Parallel Tree-sitter check runner with file caching.

pub mod buffer;
pub mod duplicates;
pub mod extract_file;
pub mod fix;
pub mod ide;
pub mod imports;
mod options;
mod remote_cache;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    mem,
    path::Path,
    time::Instant,
};

use kiban_core::{
    cache::{CacheSource, DuplicateFragment, EvalCache, FileStructureSummary},
    diagnostic::{Diagnostic, sort_diagnostics},
    error::KibanError,
    plan::{DisableConfig, OrganizeImportsConfig, Plan, Severity, TaskQueueConfig},
    trust::TrustLevel,
};
use kiban_syntax::{
    Parser, Tree,
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::{apply_suppressions_with_config, collect_suppressions_with_config},
    lang::Language,
};
use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};

pub use self::options::{
    CheckOptions, CheckOptionsBuilder, CheckReport, effective_disable_from_plan,
};
use self::{
    duplicates::{
        BaselineErrors, DuplicateRunner, is_duplicates_enabled, strip_duplicate_suppressions,
    },
    imports::{
        ORGANIZE_IMPORTS_RULE, maybe_organize_imports_diagnostic, supports_import_organization,
    },
    options::{
        CacheState, DuplicateMode, StructureMode, effective_disable_config,
        effective_generated_config, effective_generated_from_plan, effective_ignore_config,
    },
    remote_cache::{open_check_cache, save_cache_if_needed},
};
use crate::{
    adapters::run_adapters_on_files,
    artifacts::{EvidenceRequirement, load_all_artifacts},
    baseline_ref::filter_diagnostics_against_ref,
    checks::{Selector, evaluate_native_checks, rule_selected},
    files::{DiscoveredFile, FileScope},
    ignore_eval::{
        DiscoveredWithSuppressions, discover_and_filter_files,
        discover_and_filter_with_suppressions,
    },
    rules::CompiledRules,
    structure::{
        CODE_STRUCTURE_RULE, RUST_STRUCTURE_RULE, evaluate_polyglot_structure,
        evaluate_rust_structure, is_structure_active, summarize_rust_file,
    },
    suppressions::apply_count_ratchet,
    task_queue::{
        SuppressionSite, collect_inline_suppression_sites, run_task_queue_audit,
        source_may_contain_suppression,
    },
};

const SHEBANG_PEEK_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskScanMode {
    Disabled,
    Enabled,
}

struct FileOutcome {
    display_path: String,
    blake3: String,
    diagnostics: Vec<Diagnostic>,
    structure: Option<FileStructureSummary>,
    duplicates: Option<Vec<DuplicateFragment>>,
    inline_suppressions: Vec<SuppressionSite>,
    timings: BTreeMap<String, u64>,
    hit_cache: bool,
}

struct AggregatedPass {
    report: CheckReport,
    cache_state: CacheState,
    live_paths: BTreeSet<String>,
    rust_summaries: BTreeMap<String, FileStructureSummary>,
    duplicate_fragments: BTreeMap<String, Vec<DuplicateFragment>>,
    inline_suppressions: Vec<SuppressionSite>,
}

fn aggregate_outcomes(
    outcomes: Vec<Option<FileOutcome>>,
    plan: &Plan,
    selectors: &[Selector],
    cache_source: CacheSource,
    cache: &mut EvalCache,
) -> AggregatedPass {
    let mut pass = AggregatedPass {
        report: CheckReport {
            files_scanned: 0,
            cache_hits: 0,
            cache_source,
            elapsed_micros: 0,
            diagnostics: Vec::new(),
            rule_timings_micros: BTreeMap::new(),
            artifacts: None,
            loaded_artifacts: None,
        },
        cache_state: CacheState::Clean,
        live_paths: BTreeSet::new(),
        rust_summaries: BTreeMap::new(),
        duplicate_fragments: BTreeMap::new(),
        inline_suppressions: Vec::new(),
    };

    for outcome in outcomes.into_iter().flatten() {
        pass.report.files_scanned += 1;
        pass.live_paths.insert(outcome.display_path.clone());
        pass.inline_suppressions.extend(outcome.inline_suppressions);
        for (rule_id, micros) in outcome.timings {
            *pass.report.rule_timings_micros.entry(rule_id).or_insert(0) += micros;
        }
        if let Some(summary) = &outcome.structure {
            pass.rust_summaries
                .insert(outcome.display_path.clone(), summary.clone());
        }
        if let Some(frags) = &outcome.duplicates
            && !frags.is_empty()
        {
            pass.duplicate_fragments
                .insert(outcome.display_path.clone(), frags.clone());
        }
        if outcome.hit_cache {
            pass.report.cache_hits += 1;
        } else {
            pass.cache_state = CacheState::Dirty;
            cache.record_full(
                outcome.display_path,
                outcome.blake3,
                outcome.diagnostics.clone(),
                outcome.structure,
                outcome.duplicates,
            );
        }
        collect_selected_diagnostics(
            &mut pass.report.diagnostics,
            outcome.diagnostics,
            plan,
            selectors,
        );
    }

    pass
}

/// Runs native Tree-sitter rules over repo files in parallel.
///
/// Parses each uncached file once, checks mute tags, and updates the cache.
///
/// # Errors
///
/// Fails with [`KibanError`] on bad globs, read errors, or grammar errors.
pub fn run_check(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
) -> Result<CheckReport, KibanError> {
    let start = Instant::now();
    let rules = CompiledRules::from_plan(plan)?;
    let organize_cfg = plan.resolve_imports_config()?.organize;
    let organize_severity = if plan.is_strict() { Severity::Error } else { Severity::Warn };
    let structure_mode = resolve_structure_mode(plan, options);
    let duplicate_mode = if is_duplicates_enabled(plan) {
        DuplicateMode::Enabled
    } else {
        DuplicateMode::Disabled
    };
    let duplicate_runner = DuplicateRunner::from_plan(plan, &options.selectors)?;
    let (task_queue_cfg, task_scan_mode) = resolve_task_queue_mode(plan, options)?;
    let DiscoveredWithSuppressions {
        files: discovered,
        diagnostics: ignore_diags,
        suppression_sites: ignore_sites,
    } = discover_filtered_files(repo_root, plan, options)?;
    let generated_cfg = effective_generated_config(plan, options);
    let disable_cfg = effective_disable_config(plan, options);

    let mut cache_handles = open_check_cache(repo_root, plan, options);

    let file_eval_ctx = FileEvalContext {
        rules: &rules,
        selectors: &options.selectors,
        structure_mode,
        duplicate_mode,
        duplicate_runner: duplicate_runner.as_ref(),
        organize_cfg: &organize_cfg,
        organize_severity,
        task_scan_mode,
        cache: &cache_handles.cache,
        generated_cfg: &generated_cfg,
        disable_cfg: &disable_cfg,
        timings: options.timings,
    };
    let outcomes: Vec<Option<FileOutcome>> = discovered
        .par_iter()
        .map_init(Parser::new, |parser, file| {
            evaluate_one_file(parser, file, &file_eval_ctx)
        })
        .collect::<Result<Vec<_>, KibanError>>()?;

    let mut pass = aggregate_outcomes(
        outcomes,
        plan,
        &options.selectors,
        cache_handles.source,
        &mut cache_handles.cache,
    );
    pass.report.diagnostics.extend(ignore_diags);
    if task_scan_mode == TaskScanMode::Enabled {
        apply_task_queue_audit(
            repo_root,
            plan,
            options,
            &task_queue_cfg,
            ignore_sites,
            &mut pass,
        )?;
    }
    run_workspace_checks(
        repo_root,
        plan,
        options,
        &discovered,
        structure_mode,
        duplicate_runner.as_ref(),
        &cache_handles.cache,
        &generated_cfg,
        &disable_cfg,
        &mut pass,
    )?;

    save_cache_if_needed(
        cache_handles.target.as_ref(),
        cache_handles.remote.as_deref(),
        &mut cache_handles.cache,
        options,
        &pass.live_paths,
        pass.cache_state,
        cache_handles.source,
    )?;

    let gated = if let Some(git_ref) = &options.baseline_from_ref {
        filter_diagnostics_against_ref(repo_root, plan, options, git_ref, pass.report.diagnostics)?
    } else {
        pass.report.diagnostics
    };

    let scoped_paths = (!matches!(options.scope, FileScope::All)).then_some(&pass.live_paths);
    let mut final_diagnostics = apply_count_ratchet(
        repo_root,
        &plan.suppressions,
        options.ratchet_mode,
        gated,
        scoped_paths,
    )?;
    sort_diagnostics(&mut final_diagnostics);

    pass.report.diagnostics = final_diagnostics;
    pass.report.elapsed_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    Ok(pass.report)
}

fn resolve_task_queue_mode(
    plan: &Plan,
    options: &CheckOptions,
) -> Result<(TaskQueueConfig, TaskScanMode), KibanError> {
    let mut cfg = plan.task_queue.clone();
    cfg.apply_cli_override(&options.task_queue)?;
    let mode = if cfg.is_enabled() { TaskScanMode::Enabled } else { TaskScanMode::Disabled };
    Ok((cfg, mode))
}

fn apply_task_queue_audit(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    task_queue_cfg: &TaskQueueConfig,
    mut sites: Vec<SuppressionSite>,
    pass: &mut AggregatedPass,
) -> Result<(), KibanError> {
    sites.append(&mut pass.inline_suppressions);
    let task_diags =
        run_task_queue_audit(repo_root, task_queue_cfg, &options.extra_task_rows, &sites)?;
    collect_selected_diagnostics(
        &mut pass.report.diagnostics,
        task_diags,
        plan,
        &options.selectors,
    );
    Ok(())
}

fn discover_filtered_files(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
) -> Result<DiscoveredWithSuppressions, KibanError> {
    let ignore_cfg = effective_ignore_config(plan, options);
    let root_config = plan
        .sources
        .first()
        .map_or(".kiban/init.luau", String::as_str);
    discover_and_filter_with_suppressions(
        repo_root,
        &plan.repo.generated,
        &ignore_cfg,
        &options.scope,
        root_config,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "workspace pass aggregates structure, cross-file clones, native checks, and adapters"
)]
fn run_workspace_checks(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    discovered: &[DiscoveredFile],
    structure_mode: StructureMode,
    duplicate_runner: Option<&DuplicateRunner>,
    cache: &EvalCache,
    generated_cfg: &GeneratedFilterConfig,
    disable_cfg: &DisableConfig,
    pass: &mut AggregatedPass,
) -> Result<(), KibanError> {
    if structure_mode == StructureMode::Enabled {
        pass.report.diagnostics.extend(evaluate_rust_structure(
            repo_root,
            plan,
            discovered,
            &pass.rust_summaries,
        )?);
    }
    if matches!(options.scope, FileScope::All)
        && rule_selected(plan, &options.selectors, CODE_STRUCTURE_RULE)
    {
        pass.report
            .diagnostics
            .extend(evaluate_polyglot_structure(repo_root, plan, discovered)?);
    }

    if let Some(runner) = duplicate_runner {
        let baseline_errors = if structure_mode == StructureMode::Enabled {
            BaselineErrors::Skip
        } else {
            BaselineErrors::Emit
        };
        if matches!(options.scope, FileScope::All) {
            pass.report.diagnostics.extend(runner.detect_workspace(
                repo_root,
                &pass.duplicate_fragments,
                baseline_errors,
            ));
        } else {
            let changed_paths: BTreeSet<String> =
                discovered.iter().map(|f| f.display_path.clone()).collect();
            let mut full_fragments = pass.duplicate_fragments.clone();
            populate_unchanged_fragments(
                repo_root,
                plan,
                options,
                runner,
                cache,
                generated_cfg,
                disable_cfg,
                &changed_paths,
                &mut full_fragments,
            )?;
            pass.report
                .diagnostics
                .extend(runner.detect_workspace_filtered(
                    repo_root,
                    &full_fragments,
                    BaselineErrors::Skip,
                    &BTreeMap::new(),
                    Some(&changed_paths),
                ));
        }
    }

    pass.report.diagnostics.extend(evaluate_native_checks(
        repo_root,
        plan,
        discovered,
        &options.selectors,
    )?);

    pass.report.diagnostics.extend(run_adapters_on_files(
        repo_root,
        plan,
        discovered,
        &options.selectors,
        TrustLevel::Trusted,
        None,
    )?);

    let mut artifacts_cfg = plan.resolve_artifacts()?;
    if let Some(cli_ov) = &options.artifacts_override {
        artifacts_cfg = artifacts_cfg.with_cli_overrides(cli_ov.clone());
    }
    if !artifacts_cfg.is_empty() {
        let ignore_cfg = effective_ignore_config(plan, options);
        let requirement = if options.require_evidence {
            EvidenceRequirement::RequireEvidence
        } else {
            EvidenceRequirement::FromPolicy
        };
        let mut loaded = load_all_artifacts(
            repo_root,
            &artifacts_cfg,
            &ignore_cfg,
            disable_cfg,
            requirement,
        )?;
        let loaded_diags = mem::take(&mut loaded.diagnostics);
        collect_selected_diagnostics(
            &mut pass.report.diagnostics,
            loaded_diags,
            plan,
            &options.selectors,
        );
        pass.report.artifacts = Some(loaded.summary.clone());
        pass.report.loaded_artifacts = Some(Box::new(loaded));
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "hydrates unchanged peer fragments for --changed cross-file clone checks"
)]
fn populate_unchanged_fragments(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    runner: &DuplicateRunner,
    cache: &EvalCache,
    generated_cfg: &GeneratedFilterConfig,
    disable_cfg: &DisableConfig,
    changed_paths: &BTreeSet<String>,
    fragments: &mut BTreeMap<String, Vec<DuplicateFragment>>,
) -> Result<(), KibanError> {
    if fragments.is_empty() {
        return Ok(());
    }
    let active_langs: BTreeSet<Language> = changed_paths
        .iter()
        .filter_map(|path| Language::from_path(Path::new(path)))
        .collect();
    if active_langs.is_empty() {
        return Ok(());
    }
    let ignore_cfg = effective_ignore_config(plan, options);
    let (kept_files, _) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &ignore_cfg,
        &FileScope::All,
    )?;
    let mut parser = Parser::new();
    for file in kept_files {
        if changed_paths.contains(&file.display_path) {
            continue;
        }
        let Some(lang) = Language::from_path(&file.path) else {
            continue;
        };
        if !active_langs.contains(&lang) || !runner.accepts(lang, &file.display_path) {
            continue;
        }
        let Ok(source) = fs::read(&file.path) else {
            continue;
        };
        if classify_generated(&file.display_path, &source, generated_cfg).is_some() {
            continue;
        }
        let digest = blake3::hash(&source).to_hex().to_string();
        if let Some(cached) = cache.lookup_full(&file.display_path, &digest)
            && let Some(frags) = cached.duplicates
        {
            if !frags.is_empty() {
                fragments.insert(file.display_path, frags.to_vec());
            }
            continue;
        }
        let Some(grammar) = lang.try_grammar() else {
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(&source, None) else {
            continue;
        };
        let suppressions =
            collect_suppressions_with_config(&file.display_path, &tree, &source, disable_cfg);
        let frags = runner.extract(&file.display_path, lang, &tree, &source, &suppressions);
        if !frags.is_empty() {
            fragments.insert(file.display_path, frags);
        }
    }
    Ok(())
}

struct FileEvalContext<'a> {
    rules: &'a CompiledRules,
    selectors: &'a [Selector],
    structure_mode: StructureMode,
    duplicate_mode: DuplicateMode,
    duplicate_runner: Option<&'a DuplicateRunner>,
    organize_cfg: &'a OrganizeImportsConfig,
    organize_severity: Severity,
    task_scan_mode: TaskScanMode,
    cache: &'a EvalCache,
    generated_cfg: &'a GeneratedFilterConfig,
    disable_cfg: &'a DisableConfig,
    timings: bool,
}

fn resolve_structure_mode(plan: &Plan, options: &CheckOptions) -> StructureMode {
    let enabled = matches!(options.scope, FileScope::All)
        && if options.selectors.is_empty() {
            is_structure_active(plan)
        } else {
            rule_selected(plan, &options.selectors, RUST_STRUCTURE_RULE)
        };
    if enabled { StructureMode::Enabled } else { StructureMode::Disabled }
}

fn collect_selected_diagnostics(
    out: &mut Vec<Diagnostic>,
    file_diags: Vec<Diagnostic>,
    plan: &Plan,
    selectors: &[Selector],
) {
    if selectors.is_empty() {
        out.extend(file_diags);
    } else {
        out.extend(
            file_diags
                .into_iter()
                .filter(|diag| rule_selected(plan, selectors, &diag.rule_id)),
        );
    }
}

fn try_cached_outcome(
    ctx: &FileEvalContext<'_>,
    file: &DiscoveredFile,
    lang: Language,
    digest: &str,
) -> Option<FileOutcome> {
    if ctx.timings || ctx.organize_cfg.enabled {
        return None;
    }
    let cached = ctx.cache.lookup_full(&file.display_path, digest)?;
    let needs_summary = lang == Language::Rust && ctx.structure_mode == StructureMode::Enabled;
    let needs_dups = ctx
        .duplicate_runner
        .is_some_and(|r| r.accepts(lang, &file.display_path));
    ((!needs_summary || cached.structure.is_some()) && (!needs_dups || cached.duplicates.is_some()))
        .then(|| FileOutcome {
            display_path: file.display_path.clone(),
            blake3: digest.to_owned(),
            diagnostics: cached.diagnostics.to_vec(),
            structure: cached.structure.cloned(),
            duplicates: cached.duplicates.map(<[DuplicateFragment]>::to_vec),
            inline_suppressions: Vec::new(),
            timings: BTreeMap::new(),
            hit_cache: true,
        })
}

fn evaluate_one_file(
    parser: &mut Parser,
    file: &DiscoveredFile,
    ctx: &FileEvalContext<'_>,
) -> Result<Option<FileOutcome>, KibanError> {
    let Some((lang, grammar)) = detect_active_language(&file.path, &file.display_path, ctx)?
        .and_then(|lang| lang.try_grammar().map(|grammar| (lang, grammar)))
    else {
        return Ok(None);
    };

    let source = fs::read(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
    if classify_generated(&file.display_path, &source, ctx.generated_cfg).is_some() {
        return Ok(None);
    }
    let digest = blake3::hash(&source).to_hex().to_string();
    let outcome = if let Some(mut cached) = try_cached_outcome(ctx, file, lang, &digest) {
        if ctx.task_scan_mode == TaskScanMode::Enabled
            && source_may_contain_suppression(&source, &ctx.disable_cfg.prefix)
        {
            parser
                .set_language(&grammar)
                .map_err(|err| KibanError::grammar(lang.as_key(), err))?;
            if let Some(tree) = parser.parse(&source, None) {
                let sup = collect_suppressions_with_config(
                    &file.display_path,
                    &tree,
                    &source,
                    ctx.disable_cfg,
                );
                cached.inline_suppressions =
                    collect_inline_suppression_sites(&file.display_path, &sup);
            }
        }
        cached
    } else {
        parser
            .set_language(&grammar)
            .map_err(|err| KibanError::grammar(lang.as_key(), err))?;
        let tree = parser
            .parse(&source, None)
            .ok_or_else(|| KibanError::operation("tree-sitter parse", &file.display_path))?;
        evaluate_parsed_file(ctx, file, lang, &tree, &source, digest)
    };

    Ok(Some(outcome))
}

fn evaluate_parsed_file(
    ctx: &FileEvalContext<'_>,
    file: &DiscoveredFile,
    lang: Language,
    tree: &Tree,
    source: &[u8],
    digest: String,
) -> FileOutcome {
    let structure = (lang == Language::Rust && ctx.structure_mode == StructureMode::Enabled)
        .then(|| summarize_rust_file(&file.display_path, tree, source));
    let mut suppressions =
        collect_suppressions_with_config(&file.display_path, tree, source, ctx.disable_cfg);
    let inline_suppressions = if ctx.task_scan_mode == TaskScanMode::Enabled {
        collect_inline_suppression_sites(&file.display_path, &suppressions)
    } else {
        Vec::new()
    };
    let duplicates = ctx
        .duplicate_runner
        .filter(|runner| runner.accepts(lang, &file.display_path))
        .map(|runner| runner.extract(&file.display_path, lang, tree, source, &suppressions));
    if ctx.duplicate_mode == DuplicateMode::Enabled {
        strip_duplicate_suppressions(&mut suppressions);
    }
    let (mut raw_diags, timings) = if ctx.timings {
        ctx.rules
            .evaluate_tree_timed(lang, &file.display_path, tree, source)
    } else {
        (
            ctx.rules
                .evaluate_tree(lang, &file.display_path, tree, source),
            BTreeMap::new(),
        )
    };
    if let Some(diag) = maybe_organize_imports_diagnostic(
        lang,
        &file.display_path,
        tree,
        source,
        ctx.organize_cfg,
        ctx.organize_severity,
    ) {
        raw_diags.push(diag);
    }
    let diagnostics = apply_suppressions_with_config(
        &file.display_path,
        &suppressions,
        raw_diags,
        ctx.disable_cfg,
    );
    FileOutcome {
        display_path: file.display_path.clone(),
        blake3: digest,
        diagnostics,
        structure,
        duplicates,
        inline_suppressions,
        timings,
        hit_cache: false,
    }
}

fn detect_active_language(
    path: &Path,
    display_path: &str,
    ctx: &FileEvalContext<'_>,
) -> Result<Option<Language>, KibanError> {
    let organize_active = ctx.organize_cfg.enabled
        && (ctx.selectors.is_empty()
            || ctx
                .selectors
                .iter()
                .any(|sel| sel.matches_id(ORGANIZE_IMPORTS_RULE)));
    if let Some(lang) = Language::from_path(path) {
        let active = ctx.task_scan_mode == TaskScanMode::Enabled
            || ctx.rules.may_match_selectors(lang, ctx.selectors)
            || (lang == Language::Rust && ctx.structure_mode == StructureMode::Enabled)
            || ctx
                .duplicate_runner
                .is_some_and(|runner| runner.accepts(lang, display_path))
            || (organize_active && supports_import_organization(lang));
        return Ok(active.then_some(lang));
    }
    let bash_needed = ctx.task_scan_mode == TaskScanMode::Enabled
        || ctx.rules.may_match_selectors(Language::Bash, ctx.selectors)
        || ctx
            .duplicate_runner
            .is_some_and(|runner| runner.accepts(Language::Bash, display_path));
    if path.extension().is_some() || !bash_needed {
        return Ok(None);
    }
    let mut handle = File::open(path).map_err(|err| KibanError::io(path, err))?;
    let mut buf = [0u8; SHEBANG_PEEK_BYTES];
    let n = handle
        .read(&mut buf)
        .map_err(|err| KibanError::io(path, err))?;
    Ok(buf.get(..n).and_then(Language::from_shebang))
}
