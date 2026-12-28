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
    path::{Path, PathBuf},
    time::Instant,
};

use kiban_core::{
    cache::{
        CacheMode, CacheSource, DuplicateFragment, EvalCache, FileStructureSummary,
        default_cache_file,
    },
    diagnostic::{Diagnostic, sort_diagnostics},
    error::KibanError,
    plan::{AuditLevel, DisableConfig, IgnoreConfig, OrganizeImportsConfig, Plan, Severity},
    private_io::ParentDirPolicy,
    trust::TrustLevel,
};
use kiban_syntax::{
    Parser, Tree,
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::{apply_suppressions_with_config, collect_suppressions_with_config},
    lang::Language,
};
use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};
use serde_json::Value;

pub use self::options::{CheckOptions, CheckOptionsBuilder, CheckReport};
use self::{
    duplicates::{
        BaselineErrors, DuplicateRunner, is_duplicates_enabled, strip_duplicate_suppressions,
    },
    imports::{
        ORGANIZE_IMPORTS_RULE, maybe_organize_imports_diagnostic, supports_import_organization,
    },
    options::{CacheState, DuplicateMode, StructureMode},
    remote_cache::{load_eval_cache, open_remote_cache, save_cache_if_needed},
};
use crate::{
    adapters::run_adapters_on_files,
    artifacts::{EvidenceRequirement, load_all_artifacts},
    baseline_ref::filter_diagnostics_against_ref,
    checks::{Selector, evaluate_native_checks, rule_selected},
    files::{DiscoveredFile, FileScope},
    ignore_eval::discover_and_filter_files,
    rules::CompiledRules,
    structure::{
        CODE_STRUCTURE_RULE, RUST_STRUCTURE_RULE, evaluate_polyglot_structure,
        evaluate_rust_structure, is_structure_active, summarize_rust_file,
    },
    suppressions::apply_count_ratchet,
};

const SHEBANG_PEEK_BYTES: usize = 256;

struct FileOutcome {
    display_path: String,
    blake3: String,
    diagnostics: Vec<Diagnostic>,
    structure: Option<FileStructureSummary>,
    duplicates: Option<Vec<DuplicateFragment>>,
    timings: BTreeMap<String, u64>,
    hit_cache: bool,
}

struct AggregatedPass {
    report: CheckReport,
    cache_state: CacheState,
    live_paths: BTreeSet<String>,
    rust_summaries: BTreeMap<String, FileStructureSummary>,
    duplicate_fragments: BTreeMap<String, Vec<DuplicateFragment>>,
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
    };

    for outcome in outcomes.into_iter().flatten() {
        pass.report.files_scanned += 1;
        pass.live_paths.insert(outcome.display_path.clone());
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

/// Runs native Tree-sitter rules over the repository in parallel.
///
/// Parses each uncached file once in memory, checks `kiban-ignore` directives,
/// and updates the `(path, blake3, config_digest)` cache when enabled.
///
/// # Errors
///
/// Fails with [`KibanError`] on invalid rule globs, file discovery errors,
/// read failures, or grammar setup errors.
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
    let (discovered, ignore_diags) = discover_filtered_files(repo_root, plan, options)?;
    let generated_cfg = effective_generated_config(plan, options);
    let disable_cfg = effective_disable_config(plan, options);

    let cache_target = resolve_cache_target(repo_root, options);
    let remote = (options.cache_mode == CacheMode::Enabled)
        .then(|| options.remote_cache.as_ref().and_then(open_remote_cache))
        .flatten();
    let signing_key = options
        .remote_cache
        .as_ref()
        .map(|cfg| cfg.signing_key.as_str())
        .filter(|key| !key.trim().is_empty());
    let (mut cache, cache_source) = load_eval_cache(
        cache_target.as_ref().map(|target| target.path.as_path()),
        remote.as_deref(),
        &plan.config_digest,
        signing_key,
    );

    let file_eval_ctx = FileEvalContext {
        rules: &rules,
        selectors: &options.selectors,
        structure_mode,
        duplicate_mode,
        duplicate_runner: duplicate_runner.as_ref(),
        organize_cfg: &organize_cfg,
        organize_severity,
        cache: &cache,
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

    let mut pass = aggregate_outcomes(outcomes, plan, &options.selectors, cache_source, &mut cache);
    pass.report.diagnostics.extend(ignore_diags);
    run_workspace_checks(
        repo_root,
        plan,
        options,
        &discovered,
        structure_mode,
        duplicate_runner.as_ref(),
        &cache,
        &generated_cfg,
        &disable_cfg,
        &mut pass,
    )?;

    save_cache_if_needed(
        cache_target.as_ref(),
        remote.as_deref(),
        &mut cache,
        options,
        &pass.live_paths,
        pass.cache_state,
        cache_source,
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

fn discover_filtered_files(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
) -> Result<(Vec<DiscoveredFile>, Vec<Diagnostic>), KibanError> {
    let ignore_cfg = effective_ignore_config(plan, options);
    discover_and_filter_files(repo_root, &plan.repo.generated, &ignore_cfg, &options.scope)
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

fn effective_ignore_config(plan: &Plan, options: &CheckOptions) -> IgnoreConfig {
    let mut cfg = plan.ignore.clone();
    if let Some(level) = options.on_unused_ignore {
        cfg.on_unused_ignore = level;
        cfg.nested_on_unused = None;
    }
    if let Some(level) = options.on_missing_reason {
        cfg.on_missing_reason = level;
        cfg.nested_on_missing_reason = None;
    }
    cfg.apply_nested_override(&options.nested_ignore);
    cfg
}

/// Resolves [`DisableConfig`] from `plan` and `configure "disable"` overrides.
#[must_use]
#[inline(never)]
pub(crate) fn effective_disable_from_plan(plan: &Plan) -> DisableConfig {
    let mut cfg = plan.disable_config.clone();
    if let Some(val) = plan.overrides.get("disable") {
        if let Some(prefix) = val.get("prefix").and_then(Value::as_str) {
            prefix.clone_into(&mut cfg.prefix);
        }
        if let Some(raw) = val.get("on_unused_disable").and_then(Value::as_str)
            && let Ok(parsed) = AuditLevel::parse(raw)
        {
            cfg.on_unused_disable = parsed;
        }
        if let Some(raw) = val.get("on_missing_reason").and_then(Value::as_str)
            && let Ok(parsed) = AuditLevel::parse(raw)
        {
            cfg.on_missing_reason = parsed;
        }
    }
    cfg
}

fn effective_disable_config(plan: &Plan, options: &CheckOptions) -> DisableConfig {
    let mut cfg = effective_disable_from_plan(plan);
    if let Some(level) = options.on_unused_disable {
        cfg.on_unused_disable = level;
    }
    if let Some(level) = options.on_missing_reason {
        cfg.on_missing_reason = level;
    }
    cfg
}

/// Resolves [`GeneratedFilterConfig`] from `configure "generated"` overrides.
#[must_use]
#[inline(never)]
pub(crate) fn effective_generated_from_plan(plan: &Plan) -> GeneratedFilterConfig {
    let mut cfg = GeneratedFilterConfig::default();
    if let Some(val) = plan.overrides.get("generated") {
        if let Some(skip) = val.get("skip_generated").and_then(Value::as_bool) {
            cfg.skip_generated = skip;
        }
        if let Some(bytes) = val
            .get("header_scan_bytes")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
        {
            cfg.header_scan_bytes = bytes;
        }
        if let Some(arr) = val.get("markers").and_then(Value::as_array) {
            cfg.markers = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(arr) = val.get("patterns").and_then(Value::as_array) {
            cfg.patterns = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(mini) = val.get("minified") {
            if let Some(en) = mini.get("enabled").and_then(Value::as_bool) {
                cfg.minified.enabled = en;
            }
            if let Some(n) = mini
                .get("sample_bytes")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.sample_bytes = n;
            }
            if let Some(n) = mini
                .get("min_size")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.min_size = n;
            }
            if let Some(n) = mini
                .get("min_max_line_len")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            {
                cfg.minified.min_max_line_len = n;
            }
            if let Some(ratio) = mini.get("max_whitespace_ratio").and_then(Value::as_f64) {
                cfg.minified.max_whitespace_ratio = ratio;
            }
        }
    }
    cfg
}

fn effective_generated_config(plan: &Plan, options: &CheckOptions) -> GeneratedFilterConfig {
    let mut cfg = effective_generated_from_plan(plan);
    if options.include_generated {
        cfg.skip_generated = false;
    }
    cfg
}

struct FileEvalContext<'a> {
    rules: &'a CompiledRules,
    selectors: &'a [Selector],
    structure_mode: StructureMode,
    duplicate_mode: DuplicateMode,
    duplicate_runner: Option<&'a DuplicateRunner>,
    organize_cfg: &'a OrganizeImportsConfig,
    organize_severity: Severity,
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

pub(super) struct CacheTarget {
    pub path: PathBuf,
    pub policy: ParentDirPolicy,
}

fn resolve_cache_target(repo_root: &Path, options: &CheckOptions) -> Option<CacheTarget> {
    match options.cache_mode {
        CacheMode::Enabled => options
            .cache_file
            .clone()
            .map(|path| CacheTarget {
                path,
                policy: ParentDirPolicy::PreserveExisting,
            })
            .or_else(|| {
                default_cache_file(repo_root).map(|path| CacheTarget {
                    path,
                    policy: ParentDirPolicy::EnforcePrivate,
                })
            }),
        CacheMode::Disabled => None,
    }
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
            timings: BTreeMap::new(),
            hit_cache: true,
        })
}

fn evaluate_one_file(
    parser: &mut Parser,
    file: &DiscoveredFile,
    ctx: &FileEvalContext<'_>,
) -> Result<Option<FileOutcome>, KibanError> {
    let Some((lang, grammar)) = detect_active_language(
        &file.path,
        &file.display_path,
        ctx.rules,
        ctx.selectors,
        ctx.structure_mode,
        ctx.duplicate_runner,
        ctx.organize_cfg,
    )?
    .and_then(|lang| lang.try_grammar().map(|grammar| (lang, grammar))) else {
        return Ok(None);
    };

    let source = fs::read(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
    if classify_generated(&file.display_path, &source, ctx.generated_cfg).is_some() {
        return Ok(None);
    }
    let digest = blake3::hash(&source).to_hex().to_string();
    let outcome = if let Some(cached) = try_cached_outcome(ctx, file, lang, &digest) {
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
        timings,
        hit_cache: false,
    }
}

fn detect_active_language(
    path: &Path,
    display_path: &str,
    rules: &CompiledRules,
    selectors: &[Selector],
    structure_mode: StructureMode,
    duplicate_runner: Option<&DuplicateRunner>,
    organize_cfg: &OrganizeImportsConfig,
) -> Result<Option<Language>, KibanError> {
    let organize_active = organize_cfg.enabled
        && (selectors.is_empty()
            || selectors
                .iter()
                .any(|sel| sel.matches_id(ORGANIZE_IMPORTS_RULE)));
    if let Some(lang) = Language::from_path(path) {
        let active = rules.may_match_selectors(lang, selectors)
            || (lang == Language::Rust && structure_mode == StructureMode::Enabled)
            || duplicate_runner.is_some_and(|runner| runner.accepts(lang, display_path))
            || (organize_active && supports_import_organization(lang));
        return Ok(active.then_some(lang));
    }
    let bash_needed = rules.may_match_selectors(Language::Bash, selectors)
        || duplicate_runner.is_some_and(|runner| runner.accepts(Language::Bash, display_path));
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
