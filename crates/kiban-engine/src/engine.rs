//! Parallel Tree-sitter check runner with file caching.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

use kiban_core::cache::{CacheMode, EvalCache, default_cache_file};
use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::Parser;
use kiban_syntax::ignore::{apply_suppressions, collect_suppressions};
use kiban_syntax::lang::Language;
use rayon::prelude::{IntoParallelRefIterator, ParallelIterator};
use serde::Serialize;

use crate::files::{DiscoveredFile, FileScope, discover_files};
use crate::rules::CompiledRules;

const SHEBANG_PEEK_BYTES: usize = 256;

/// Options controlling one `kiban check` evaluation pass.
#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    /// Files to include (`All` or `Changed`).
    pub scope: FileScope,
    /// Whether to read and update the incremental BLAKE3 cache.
    pub cache_mode: CacheMode,
    /// Optional cache file path overriding the default.
    pub cache_file: Option<PathBuf>,
}

/// Summary and findings produced by [`run_check`].
#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    /// Total regular files checked or served from cache.
    pub files_scanned: usize,
    /// Files served from cache without parsing.
    pub cache_hits: usize,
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
    hit_cache: bool,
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
    let discovered = discover_files(repo_root, &plan.repo.generated, &options.scope)?;

    let cache_path = match options.cache_mode {
        CacheMode::Enabled => options
            .cache_file
            .clone()
            .or_else(|| default_cache_file(repo_root)),
        CacheMode::Disabled => None,
    };
    let mut cache = cache_path.as_deref().map_or_else(
        || EvalCache::new(&plan.config_digest),
        |path| EvalCache::load(path, &plan.config_digest),
    );

    let outcomes: Vec<Option<FileOutcome>> = discovered
        .par_iter()
        .map_init(Parser::new, |parser, file| {
            evaluate_one_file(parser, file, &rules, &cache)
        })
        .collect::<Result<Vec<_>, KibanError>>()?;

    let mut files_scanned = 0usize;
    let mut cache_hits = 0usize;
    let mut cache_dirty = false;
    let mut diagnostics = Vec::new();
    let mut live_paths = BTreeSet::new();

    for outcome in outcomes.into_iter().flatten() {
        files_scanned += 1;
        live_paths.insert(outcome.display_path.clone());
        if outcome.hit_cache {
            cache_hits += 1;
        } else {
            cache_dirty = true;
            cache.record(
                outcome.display_path,
                outcome.blake3,
                outcome.diagnostics.clone(),
            );
        }
        diagnostics.extend(outcome.diagnostics);
    }

    if let Some(path) = cache_path.as_deref()
        && matches!(options.scope, FileScope::All)
    {
        let pruned = cache.retain_paths(&live_paths);
        if cache_dirty || pruned > 0 {
            cache.save(path)?;
        }
    }

    diagnostics.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.span.line.cmp(&b.span.line))
            .then_with(|| a.span.column.cmp(&b.span.column))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });

    let elapsed_micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
    Ok(CheckReport {
        files_scanned,
        cache_hits,
        elapsed_micros,
        diagnostics,
    })
}

fn evaluate_one_file(
    parser: &mut Parser,
    file: &DiscoveredFile,
    rules: &CompiledRules,
    cache: &EvalCache,
) -> Result<Option<FileOutcome>, KibanError> {
    let Some(lang) = detect_active_language(&file.path, rules)? else {
        return Ok(None);
    };

    let source = fs::read(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
    let digest = blake3::hash(&source).to_hex().to_string();

    if let Some(cached) = cache.lookup(&file.display_path, &digest) {
        return Ok(Some(FileOutcome {
            display_path: file.display_path.clone(),
            blake3: digest,
            diagnostics: cached.to_vec(),
            hit_cache: true,
        }));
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

    let suppressions = collect_suppressions(&file.display_path, &tree, &source);
    let raw_diags = rules.evaluate_tree(lang, &file.display_path, &tree, &source);
    let diagnostics = apply_suppressions(&file.display_path, &suppressions, raw_diags);

    Ok(Some(FileOutcome {
        display_path: file.display_path.clone(),
        blake3: digest,
        diagnostics,
        hit_cache: false,
    }))
}

fn detect_active_language(
    path: &Path,
    rules: &CompiledRules,
) -> Result<Option<Language>, KibanError> {
    if let Some(lang) = Language::from_path(path) {
        return Ok(rules.has_rules_for(lang).then_some(lang));
    }
    if path.extension().is_some() || !rules.has_rules_for(Language::Bash) {
        return Ok(None);
    }
    let mut handle = File::open(path).map_err(|err| KibanError::io(path, err))?;
    let mut buf = [0u8; SHEBANG_PEEK_BYTES];
    let n = handle
        .read(&mut buf)
        .map_err(|err| KibanError::io(path, err))?;
    Ok(Language::from_shebang(&buf[..n]))
}
