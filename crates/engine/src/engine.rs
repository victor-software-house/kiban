//! Parallel Tree-sitter check runner with file caching.

pub mod buffer;
mod duplicates;
pub mod fix;
pub mod ide;
mod remote_cache;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

use kiban_core::cache::{
    CacheMode, CacheSource, DuplicateFragment, EvalCache, FileStructureSummary, RemoteCache,
    RemoteCacheConfig, RemoteCacheWrite, default_cache_file,
};
use kiban_core::diagnostic::{Diagnostic, sort_diagnostics};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_core::trust::TrustLevel;
use kiban_syntax::Parser;
use kiban_syntax::ignore::{apply_suppressions, collect_suppressions};
use kiban_syntax::lang::Language;
use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};
use serde::Serialize;

use self::duplicates::{
    BaselineErrors, DuplicateRunner, is_duplicates_enabled, strip_duplicate_suppressions,
};
use self::remote_cache::open_remote_cache;
use crate::adapters::run_adapters_on_files;
use crate::checks::{Selector, evaluate_native_checks, rule_selected};
use crate::files::{DiscoveredFile, FileScope, discover_files};
use crate::rules::CompiledRules;
use crate::structure::{
    RUST_STRUCTURE_RULE, evaluate_rust_structure, is_structure_active, summarize_rust_file,
};

const SHEBANG_PEEK_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StructureMode {
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DuplicateMode {
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CacheState {
    Clean,
    Dirty,
}

/// Options controlling one `kiban check` evaluation pass.
#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    /// Files to include (`All` or `Changed`).
    pub scope: FileScope,
    /// Whether to read and update the incremental BLAKE3 cache.
    pub cache_mode: CacheMode,
    /// Optional cache file path overriding the default.
    pub cache_file: Option<PathBuf>,
    /// Optional remote BLAKE3 cache consulted when the local cache is cold.
    pub remote_cache: Option<RemoteCacheConfig>,
    /// Optional rule/check selectors (for example `rust:structure`,
    /// `workflow/*`). When empty, every rule and native check enabled by the
    /// plan runs.
    pub selectors: Vec<Selector>,
}

/// Summary and findings produced by [`run_check`].
#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    /// Total regular files checked or served from cache.
    pub files_scanned: usize,
    /// Files served from cache without parsing.
    pub cache_hits: usize,
    /// Where the evaluation cache came from (`cold`, `local`, or `remote`).
    pub cache_source: CacheSource,
    /// Elapsed wall time in microseconds.
    pub elapsed_micros: u64,
    /// Sorted findings across all scanned files.
    pub diagnostics: Vec<Diagnostic>,
}

impl CheckReport {
    /// Returns true when at least one diagnostic has [`Severity::Error`].
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diag| diag.severity == Severity::Error)
    }
}

struct FileOutcome {
    display_path: String,
    blake3: String,
    diagnostics: Vec<Diagnostic>,
    structure: Option<FileStructureSummary>,
    duplicates: Option<Vec<DuplicateFragment>>,
    hit_cache: bool,
}

struct AggregatedPass {
    files_scanned: usize,
    cache_hits: usize,
    cache_state: CacheState,
    diagnostics: Vec<Diagnostic>,
    live_paths: BTreeSet<String>,
    rust_summaries: BTreeMap<String, FileStructureSummary>,
    duplicate_fragments: BTreeMap<String, Vec<DuplicateFragment>>,
}

fn aggregate_outcomes(
    outcomes: Vec<Option<FileOutcome>>,
    plan: &Plan,
    selectors: &[Selector],
    cache: &mut EvalCache,
) -> AggregatedPass {
    let mut pass = AggregatedPass {
        files_scanned: 0,
        cache_hits: 0,
        cache_state: CacheState::Clean,
        diagnostics: Vec::new(),
        live_paths: BTreeSet::new(),
        rust_summaries: BTreeMap::new(),
        duplicate_fragments: BTreeMap::new(),
    };

    for outcome in outcomes.into_iter().flatten() {
        pass.files_scanned += 1;
        pass.live_paths.insert(outcome.display_path.clone());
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
            pass.cache_hits += 1;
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
        collect_selected_diagnostics(&mut pass.diagnostics, outcome.diagnostics, plan, selectors);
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
    let structure_mode = resolve_structure_mode(plan, options);
    let duplicate_mode = if is_duplicates_enabled(plan) {
        DuplicateMode::Enabled
    } else {
        DuplicateMode::Disabled
    };
    let duplicate_runner = if matches!(options.scope, FileScope::All) {
        DuplicateRunner::from_plan(plan, &options.selectors)?
    } else {
        None
    };
    let discovered = discover_files(repo_root, &plan.repo.generated, &options.scope)?;

    let cache_path = resolve_cache_path(repo_root, options);
    let remote = (options.cache_mode == CacheMode::Enabled)
        .then(|| options.remote_cache.as_ref().and_then(open_remote_cache))
        .flatten();
    let signing_key = options
        .remote_cache
        .as_ref()
        .and_then(|cfg| cfg.signing_key.as_deref());
    let (mut cache, cache_source) = load_eval_cache(
        cache_path.as_deref(),
        remote.as_deref(),
        &plan.config_digest,
        signing_key,
    );

    let outcomes: Vec<Option<FileOutcome>> = discovered
        .par_iter()
        .map_init(Parser::new, |parser, file| {
            evaluate_one_file(
                parser,
                file,
                &rules,
                &options.selectors,
                structure_mode,
                duplicate_mode,
                duplicate_runner.as_ref(),
                &cache,
            )
        })
        .collect::<Result<Vec<_>, KibanError>>()?;

    let mut pass = aggregate_outcomes(outcomes, plan, &options.selectors, &mut cache);

    if structure_mode == StructureMode::Enabled {
        pass.diagnostics.extend(evaluate_rust_structure(
            repo_root,
            plan,
            &discovered,
            &pass.rust_summaries,
        )?);
    }

    if let Some(runner) = &duplicate_runner {
        let baseline_errors = if structure_mode == StructureMode::Enabled {
            BaselineErrors::Skip
        } else {
            BaselineErrors::Emit
        };
        pass.diagnostics.extend(runner.detect_workspace(
            repo_root,
            &pass.duplicate_fragments,
            baseline_errors,
        ));
    }

    pass.diagnostics.extend(evaluate_native_checks(
        repo_root,
        plan,
        &discovered,
        &options.selectors,
    )?);

    pass.diagnostics.extend(run_adapters_on_files(
        repo_root,
        plan,
        &discovered,
        &options.selectors,
        TrustLevel::Trusted,
        None,
    )?);

    save_cache_if_needed(
        cache_path.as_deref(),
        remote.as_deref(),
        &mut cache,
        options,
        &pass.live_paths,
        pass.cache_state,
        cache_source,
    )?;

    sort_diagnostics(&mut pass.diagnostics);

    let elapsed_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    Ok(CheckReport {
        files_scanned: pass.files_scanned,
        cache_hits: pass.cache_hits,
        cache_source,
        elapsed_micros,
        diagnostics: pass.diagnostics,
    })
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

fn resolve_cache_path(repo_root: &Path, options: &CheckOptions) -> Option<PathBuf> {
    match options.cache_mode {
        CacheMode::Enabled => options
            .cache_file
            .clone()
            .or_else(|| default_cache_file(repo_root)),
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

fn load_eval_cache(
    cache_path: Option<&Path>,
    remote: Option<&dyn RemoteCache>,
    config_digest: &str,
    signing_key: Option<&str>,
) -> (EvalCache, CacheSource) {
    let local = cache_path.map_or_else(
        || EvalCache::new(config_digest),
        |path| EvalCache::load(path, config_digest),
    );
    if !local.is_empty() {
        return (local, CacheSource::Local);
    }
    if let Some(backend) = remote
        && let Some(bytes) = backend.get(&local.remote_key())
        && let Some(hydrated) = EvalCache::decode_authenticated(&bytes, config_digest, signing_key)
        && !hydrated.is_empty()
    {
        return (hydrated, CacheSource::Remote);
    }
    (local, CacheSource::Cold)
}

fn save_cache_if_needed(
    cache_path: Option<&Path>,
    remote: Option<&dyn RemoteCache>,
    cache: &mut EvalCache,
    options: &CheckOptions,
    live_paths: &BTreeSet<String>,
    cache_state: CacheState,
    cache_source: CacheSource,
) -> Result<(), KibanError> {
    if !matches!(options.scope, FileScope::All) {
        return Ok(());
    }
    let pruned = if options.selectors.is_empty() { cache.retain_paths(live_paths) } else { 0 };
    let local_dirty =
        cache_state == CacheState::Dirty || pruned > 0 || cache_source == CacheSource::Remote;
    if let Some(path) = cache_path
        && local_dirty
    {
        cache.save(path)?;
    }

    let remote_write = options
        .remote_cache
        .as_ref()
        .is_some_and(|cfg| cfg.write == RemoteCacheWrite::ReadWrite);
    let signing_key = options
        .remote_cache
        .as_ref()
        .and_then(|cfg| cfg.signing_key.as_deref());
    let should_upload = remote_write
        && options.selectors.is_empty()
        && !cache.is_empty()
        && (cache_state == CacheState::Dirty || pruned > 0 || cache_source != CacheSource::Remote);
    if should_upload
        && let Some(backend) = remote
        && let Ok(encoded) = cache.encode_authenticated(signing_key)
    {
        backend.put(&cache.remote_key(), &encoded);
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "per-file worker carries explicit read-only rule and cache state"
)]
fn evaluate_one_file(
    parser: &mut Parser,
    file: &DiscoveredFile,
    rules: &CompiledRules,
    selectors: &[Selector],
    structure_mode: StructureMode,
    duplicate_mode: DuplicateMode,
    duplicate_runner: Option<&DuplicateRunner>,
    cache: &EvalCache,
) -> Result<Option<FileOutcome>, KibanError> {
    let Some(lang) = detect_active_language(
        &file.path,
        &file.display_path,
        rules,
        selectors,
        structure_mode,
        duplicate_runner,
    )?
    else {
        return Ok(None);
    };

    let source = fs::read(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
    let digest = blake3::hash(&source).to_hex().to_string();

    if let Some(cached) = cache.lookup_full(&file.display_path, &digest) {
        let needs_summary = lang == Language::Rust && structure_mode == StructureMode::Enabled;
        let needs_dups = duplicate_runner.is_some_and(|r| r.accepts(lang, &file.display_path));
        if (!needs_summary || cached.structure.is_some())
            && (!needs_dups || cached.duplicates.is_some())
        {
            return Ok(Some(FileOutcome {
                display_path: file.display_path.clone(),
                blake3: digest,
                diagnostics: cached.diagnostics.to_vec(),
                structure: cached.structure.cloned(),
                duplicates: cached.duplicates.map(<[DuplicateFragment]>::to_vec),
                hit_cache: true,
            }));
        }
    }

    parser.set_language(&lang.grammar()).map_err(|err| {
        KibanError::Eval(format!("failed to load {} grammar: {err}", lang.as_key()))
    })?;
    let Some(tree) = parser.parse(&source, None) else {
        return Err(KibanError::Eval(format!(
            "tree-sitter failed to parse {}",
            file.display_path
        )));
    };

    let structure = (lang == Language::Rust && structure_mode == StructureMode::Enabled)
        .then(|| summarize_rust_file(&file.display_path, &tree, &source));
    let mut suppressions = collect_suppressions(&file.display_path, &tree, &source);
    let duplicates = duplicate_runner
        .filter(|runner| runner.accepts(lang, &file.display_path))
        .map(|runner| runner.extract(&file.display_path, lang, &tree, &source, &suppressions));
    if duplicate_mode == DuplicateMode::Enabled {
        strip_duplicate_suppressions(&mut suppressions);
    }
    let raw_diags = rules.evaluate_tree(lang, &file.display_path, &tree, &source);
    let diagnostics = apply_suppressions(&file.display_path, &suppressions, raw_diags);

    Ok(Some(FileOutcome {
        display_path: file.display_path.clone(),
        blake3: digest,
        diagnostics,
        structure,
        duplicates,
        hit_cache: false,
    }))
}

fn detect_active_language(
    path: &Path,
    display_path: &str,
    rules: &CompiledRules,
    selectors: &[Selector],
    structure_mode: StructureMode,
    duplicate_runner: Option<&DuplicateRunner>,
) -> Result<Option<Language>, KibanError> {
    if let Some(lang) = Language::from_path(path) {
        let active = rules.may_match_selectors(lang, selectors)
            || (lang == Language::Rust && structure_mode == StructureMode::Enabled)
            || duplicate_runner.is_some_and(|runner| runner.accepts(lang, display_path));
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
    Ok(Language::from_shebang(&buf[..n]))
}
