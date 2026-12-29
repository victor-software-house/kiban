//! Runtime loader and registry for user Tree-sitter shared libraries.
//!
//! Before opening a library, [`DynamicGrammarRegistry::load`] does four checks:
//! 1. It enforces [`DynamicLoadPolicy`] to block untrusted loads in `kiban
//!    lsp`.
//! 2. It resolves paths only from explicit paths or `grammars.search_paths`.
//! 3. It checks any `sha256` hash pin on disk before loading code.
//! 4. It checks the exported C symbol, pointer, and Tree-sitter ABI range.

mod loader;
mod sha256;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, hash_map::RandomState},
    env,
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    hash::BuildHasher as _,
    io::{Error as IoError, ErrorKind, Result as IoResult},
    path::{Path, PathBuf},
    process,
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{AuditLevel, DynamicGrammarSpec, GrammarsConfig, Severity, current_platform_key},
};
use tree_sitter::Language as TsLanguage;

use self::{
    loader::{LibraryLoadError, load_ts_language},
    sha256::copy_and_hash_hex,
};
use crate::{
    ignore::CommentSyntax,
    lang::{Language, LanguageId},
};

/// Rule ID when a dynamic grammar file is missing.
pub const DYNAMIC_GRAMMAR_MISSING_RULE: &str = "kiban/dynamic-grammar-missing";
/// Rule ID when a dynamic grammar has an unsupported ABI.
pub const DYNAMIC_GRAMMAR_ABI_RULE: &str = "kiban/dynamic-grammar-abi";
/// Rule ID when a dynamic grammar fails its `sha256` pin.
pub const DYNAMIC_GRAMMAR_HASH_RULE: &str = "kiban/dynamic-grammar-hash";
/// Rule ID when opening a dynamic grammar or finding its symbol fails.
pub const DYNAMIC_GRAMMAR_LOAD_RULE: &str = "kiban/dynamic-grammar-load";
/// Rule ID when `kiban lsp` blocks dynamic grammars in an untrusted repo.
pub const DYNAMIC_GRAMMAR_UNTRUSTED_RULE: &str = "kiban/dynamic-grammar-untrusted";

const CONFIG_DIAG_PATH: &str = ".kiban/init.luau";
const CONFIG_DIAG_SPAN: Span = Span {
    line: 1,
    column: 1,
    end_line: 1,
    end_column: 1,
    byte_start: 0,
    byte_end: 0,
};

/// Trust policy for opening dynamic shared libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicLoadPolicy {
    /// Load dynamic grammars directly in CLI commands or trusted workspaces.
    Allow,
    /// Block all native shared library loads until `kiban trust` runs.
    RequireTrust,
}

/// One loaded dynamic Tree-sitter grammar and its syntax profile.
#[derive(Debug, Clone)]
pub struct LoadedDynamicGrammar {
    /// Lowercase language ID (for example `"sql"`).
    pub id: String,
    /// Resolved path of the shared library.
    pub library_path: PathBuf,
    /// Exported C symbol name for the grammar.
    pub symbol: String,
    /// Original grammar spec from `.kiban/init.luau`.
    pub spec: DynamicGrammarSpec,
    /// Verified Tree-sitter ABI version.
    pub abi_version: usize,
    /// Loaded Tree-sitter [`TsLanguage`] handle.
    pub language: TsLanguage,
}

impl LoadedDynamicGrammar {
    /// Returns the [`LanguageId`] for this dynamic grammar.
    #[must_use]
    pub fn language_id(&self) -> LanguageId {
        LanguageId::Dynamic(self.id.clone())
    }

    /// Returns borrowed comment syntax settings for inline disable scanning.
    #[must_use]
    pub fn comment_syntax(&self) -> CommentSyntax<'_> {
        CommentSyntax {
            comment_prefixes: &self.spec.comment_prefixes,
            ignored_nodes: &self.spec.ignored_nodes,
        }
    }

    /// Returns `true` when `path` matches this grammar's configured filenames
    /// or extensions.
    #[must_use]
    pub fn matches_path(&self, path: &Path) -> bool {
        self.spec.matches_path(path)
    }
}

/// Result of [`DynamicGrammarRegistry::load`].
#[derive(Debug, Default)]
pub struct DynamicLoadReport {
    /// Grammars that passed all checks.
    pub registry: DynamicGrammarRegistry,
    /// Diagnostics for missing files, bad hashes, bad ABIs, or untrusted repos.
    pub diagnostics: Vec<Diagnostic>,
}

/// Loaded dynamic Tree-sitter grammars for one CLI run or LSP session.
#[derive(Debug, Default, Clone)]
pub struct DynamicGrammarRegistry {
    grammars: BTreeMap<String, LoadedDynamicGrammar>,
}

impl DynamicGrammarRegistry {
    /// Creates an empty registry with zero dynamic grammars loaded.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Returns the process-wide count of OS shared library open attempts
    /// (`dlopen` / `LoadLibraryW`) for test verification.
    #[must_use]
    pub fn native_open_attempts() -> usize {
        loader::native_open_attempts()
    }

    /// Validates and loads all dynamic grammars declared in `config` under
    /// `policy`.
    #[must_use]
    pub fn load(
        repo_root: &Path,
        config: &GrammarsConfig,
        policy: DynamicLoadPolicy,
    ) -> DynamicLoadReport {
        match (config.disable_dynamic || config.dynamic.is_empty(), policy) {
            (true, _) => return DynamicLoadReport::default(),
            (false, DynamicLoadPolicy::RequireTrust) => {
                let names: Vec<&str> = config.dynamic.keys().map(String::as_str).collect();
                let diag = Diagnostic::builder()
                    .rule_id(DYNAMIC_GRAMMAR_UNTRUSTED_RULE)
                    .path(CONFIG_DIAG_PATH)
                    .span(CONFIG_DIAG_SPAN)
                    .severity(Severity::Warn)
                    .message(format!(
                        "dynamic Tree-sitter grammar loading skipped for [{}] because this workspace is untrusted",
                        names.join(", ")
                    ))
                    .note("Run `kiban trust` in this repository to allow loading configured native grammar libraries inside `kiban lsp`.")
                    .build();
                return DynamicLoadReport {
                    registry: Self::empty(),
                    diagnostics: vec![diag],
                };
            }
            (false, DynamicLoadPolicy::Allow) => {}
        }

        let platform_key = current_platform_key();
        let mut registry = Self::empty();
        let mut diagnostics = Vec::new();

        for (lang_id, spec) in &config.dynamic {
            match load_one_grammar(repo_root, config, lang_id, spec, platform_key) {
                Ok(loaded) => {
                    registry.grammars.insert(lang_id.clone(), loaded);
                }
                Err(maybe_diag) => {
                    if let Some(diag) = maybe_diag {
                        diagnostics.push(*diag);
                    }
                }
            }
        }

        DynamicLoadReport {
            registry,
            diagnostics,
        }
    }

    /// Returns `true` when no dynamic grammars are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.grammars.is_empty()
    }

    /// Returns the number of loaded dynamic grammars.
    #[must_use]
    pub fn len(&self) -> usize {
        self.grammars.len()
    }

    /// Iterates over all loaded dynamic grammars in deterministic language-ID
    /// order.
    pub fn iter(&self) -> impl Iterator<Item = &LoadedDynamicGrammar> {
        self.grammars.values()
    }

    /// Looks up a loaded dynamic grammar by language ID (case-insensitive).
    #[must_use]
    pub fn get(&self, lang_id: &str) -> Option<&LoadedDynamicGrammar> {
        let normalized = lang_id.trim().to_ascii_lowercase();
        self.grammars.get(&normalized)
    }

    /// Finds the first loaded dynamic grammar matching `path` by filename or
    /// extension.
    #[must_use]
    pub fn detect_path(&self, path: &Path) -> Option<&LoadedDynamicGrammar> {
        self.grammars
            .values()
            .find(|grammar| grammar.matches_path(path))
    }

    /// Detects a built-in or loaded dynamic [`LanguageId`] from `path` and
    /// optional leading shebang bytes.
    #[must_use]
    pub fn detect_language(&self, path: &Path, source: &[u8]) -> Option<LanguageId> {
        Language::from_path(path)
            .map(LanguageId::Builtin)
            .or_else(|| {
                self.detect_path(path)
                    .map(LoadedDynamicGrammar::language_id)
            })
            .or_else(|| Language::from_shebang(source).map(LanguageId::Builtin))
    }

    /// Resolves a Tree-sitter [`TsLanguage`] for either a built-in or dynamic
    /// [`LanguageId`].
    #[must_use]
    pub fn language_for_id(&self, id: &LanguageId) -> Option<TsLanguage> {
        match id {
            LanguageId::Builtin(lang) => lang.try_grammar(),
            LanguageId::Dynamic(name) => self.get(name).map(|entry| entry.language.clone()),
        }
    }

    /// Resolves a language key string into `(LanguageId, TsLanguage)` across
    /// both built-in and dynamically loaded grammars.
    #[must_use]
    pub fn resolve_key(&self, key: &str) -> Option<(LanguageId, TsLanguage)> {
        if let Some(builtin) = Language::parse_str(key) {
            let grammar = builtin.try_grammar()?;
            return Some((LanguageId::Builtin(builtin), grammar));
        }
        let loaded = self.get(key)?;
        Some((loaded.language_id(), loaded.language.clone()))
    }

    /// Returns custom comment syntax settings for `id` (empty for built-in
    /// languages).
    #[must_use]
    pub fn comment_syntax_for(&self, id: &LanguageId) -> CommentSyntax<'_> {
        match id {
            LanguageId::Builtin(_) => CommentSyntax::default(),
            LanguageId::Dynamic(name) => self
                .get(name)
                .map_or_else(CommentSyntax::default, LoadedDynamicGrammar::comment_syntax),
        }
    }
}

fn load_one_grammar(
    repo_root: &Path,
    config: &GrammarsConfig,
    lang_id: &str,
    spec: &DynamicGrammarSpec,
    platform_key: &str,
) -> Result<LoadedDynamicGrammar, Option<Box<Diagnostic>>> {
    let raw_lib = spec
        .library
        .resolve_for_platform(platform_key)
        .ok_or_else(|| {
            missing_diagnostic(
                config.on_missing,
                lang_id,
                &format!("no library entry configured for platform `{platform_key}`"),
            )
        })?;

    let resolved_path =
        resolve_library_path(repo_root, &config.search_paths, raw_lib).ok_or_else(|| {
            missing_diagnostic(
                config.on_missing,
                lang_id,
                &format!(
                    "library `{raw_lib}` not found in explicit path or configured search_paths"
                ),
            )
        })?;

    let staged = match spec.sha256.as_deref() {
        Some(expected_hash) => Some(stage_verified_library(
            lang_id,
            &resolved_path,
            expected_hash,
        )?),
        None => None,
    };
    let load_path = staged
        .as_ref()
        .map_or(resolved_path.as_path(), |entry| entry.file.as_path());

    let symbol = spec.effective_symbol(lang_id);
    let (language, abi_version) = load_ts_language(load_path, &symbol)
        .map_err(|err| map_load_error(config.on_abi_mismatch, lang_id, &err))?;
    if let Some(entry) = staged {
        entry.finish_after_load();
    }

    Ok(LoadedDynamicGrammar {
        id: lang_id.to_owned(),
        library_path: resolved_path,
        symbol,
        spec: spec.clone(),
        abi_version,
        language,
    })
}

/// Resolves `raw_lib` strictly from an explicit path (absolute or containing
/// a path separator, resolved under `repo_root`) or from `search_paths`.
/// Never scans `repo_root` directly for bare filenames unless `"."` is listed.
fn resolve_library_path(
    repo_root: &Path,
    search_paths: &[String],
    raw_lib: &str,
) -> Option<PathBuf> {
    let candidate = Path::new(raw_lib);
    if candidate.is_absolute() {
        candidate.is_file().then(|| candidate.to_path_buf())
    } else if raw_lib.contains('/') || raw_lib.contains('\\') {
        let joined = repo_root.join(candidate);
        joined.is_file().then_some(joined)
    } else {
        search_paths.iter().find_map(|dir| {
            let base = Path::new(dir);
            let full = if base.is_absolute() {
                base.join(raw_lib)
            } else {
                repo_root.join(base).join(raw_lib)
            };
            full.is_file().then_some(full)
        })
    }
}

static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);
static STAGE_SWEEP_ONCE: Once = Once::new();
const STAGE_DIR_PREFIX: &str = "kiban-grammars-";
const STALE_STAGE_MAX_AGE: Duration = Duration::from_secs(3600);
const STALE_STAGE_SWEEP_LIMIT: usize = 64;

/// Private temporary directory and staged shared-library path cleaned up on
/// drop.
struct StagedLibrary {
    dir: PathBuf,
    file: PathBuf,
    #[cfg(not(unix))]
    keep_loaded: bool,
}

impl StagedLibrary {
    #[cfg(unix)]
    fn finish_after_load(self) {
        drop(self);
    }

    #[cfg(not(unix))]
    fn finish_after_load(mut self) {
        self.keep_loaded = true;
        drop(self);
    }
}

impl Drop for StagedLibrary {
    fn drop(&mut self) {
        #[cfg(not(unix))]
        if self.keep_loaded {
            return;
        }
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_dir(&self.dir);
    }
}

/// Copies `source_path` from one open file handle into a freshly created
/// `0700` staging directory and checks its SHA-256 digest before returning the
/// staged handle.
fn stage_verified_library(
    lang_id: &str,
    source_path: &Path,
    expected: &str,
) -> Result<StagedLibrary, Option<Box<Diagnostic>>> {
    let stage_dir = create_private_stage_dir()
        .map_err(|err| Some(hash_io_diagnostic(lang_id, source_path, &err)))?;
    let ext = source_path
        .extension()
        .and_then(|val| val.to_str())
        .unwrap_or("bin");
    let staged = StagedLibrary {
        file: stage_dir.join(format!("{lang_id}.{ext}")),
        dir: stage_dir,
        #[cfg(not(unix))]
        keep_loaded: false,
    };

    let actual = copy_source_to_stage(source_path, &staged.file)
        .map_err(|err| Some(hash_io_diagnostic(lang_id, source_path, &err)))?;

    if !actual.eq_ignore_ascii_case(expected) {
        return Err(Some(Box::new(
            Diagnostic::builder()
                .rule_id(DYNAMIC_GRAMMAR_HASH_RULE)
                .path(CONFIG_DIAG_PATH)
                .span(CONFIG_DIAG_SPAN)
                .severity(Severity::Error)
                .message(format!(
                    "dynamic grammar `{lang_id}` sha256 mismatch for `{}`: expected {expected}, got {actual}",
                    source_path.display()
                ))
                .note("Update `sha256` in `.kiban/init.luau` or verify the library binary before loading.")
                .build(),
        )));
    }
    Ok(staged)
}

fn copy_source_to_stage(source_path: &Path, staged_path: &Path) -> IoResult<String> {
    let mut src = File::open(source_path)?;
    let mut dst = create_private_stage_file(staged_path)?;
    copy_and_hash_hex(&mut src, &mut dst)
}

fn create_private_stage_dir() -> IoResult<PathBuf> {
    let base = env::temp_dir();
    let pid = process::id();
    STAGE_SWEEP_ONCE.call_once(|| {
        sweep_stale_stage_dirs_in(&base, pid, STALE_STAGE_MAX_AGE, STALE_STAGE_SWEEP_LIMIT);
    });
    for _ in 0..32 {
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let nonce = RandomState::new().hash_one((pid, seq, SystemTime::now()));
        let dir = base.join(format!("{STAGE_DIR_PREFIX}{pid}-{seq}-{nonce:016x}"));
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(IoError::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique private grammar staging directory",
    ))
}

fn sweep_stale_stage_dirs_in(
    base: &Path,
    current_pid: u32,
    max_age: Duration,
    limit: usize,
) -> usize {
    let Ok(entries) = fs::read_dir(base) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        if removed >= limit {
            break;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(owner_pid) = parse_stage_dir_pid(name_str) else {
            continue;
        };
        if owner_pid == current_pid {
            continue;
        }
        let is_stale = entry
            .metadata()
            .ok()
            .filter(Metadata::is_dir)
            .and_then(|meta| meta.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age >= max_age);
        if is_stale && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn parse_stage_dir_pid(dir_name: &str) -> Option<u32> {
    let rest = dir_name.strip_prefix(STAGE_DIR_PREFIX)?;
    let (pid_str, _) = rest.split_once('-')?;
    pid_str.parse::<u32>().ok()
}

fn create_private_stage_file(path: &Path) -> IoResult<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o700);
    }
    opts.open(path)
}

fn hash_io_diagnostic(lang_id: &str, path: &Path, err: &IoError) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::builder()
            .rule_id(DYNAMIC_GRAMMAR_HASH_RULE)
            .path(CONFIG_DIAG_PATH)
            .span(CONFIG_DIAG_SPAN)
            .severity(Severity::Error)
            .message(format!(
                "dynamic grammar `{lang_id}` failed to read `{}` for sha256 verification: {err}",
                path.display()
            ))
            .build(),
    )
}

fn missing_diagnostic(level: AuditLevel, lang_id: &str, detail: &str) -> Option<Box<Diagnostic>> {
    let severity = audit_to_severity(level)?;
    Some(Box::new(
        Diagnostic::builder()
            .rule_id(DYNAMIC_GRAMMAR_MISSING_RULE)
            .path(CONFIG_DIAG_PATH)
            .span(CONFIG_DIAG_SPAN)
            .severity(severity)
            .message(format!("dynamic grammar `{lang_id}` unavailable: {detail}"))
            .note(r#"Install the shared library in `grammars.search_paths`, pass `--grammar-dir`, or set `grammars.on_missing = "ignore"`."#)
            .build(),
    ))
}

fn map_load_error(
    abi_level: AuditLevel,
    lang_id: &str,
    err: &LibraryLoadError,
) -> Option<Box<Diagnostic>> {
    match err {
        LibraryLoadError::AbiMismatch {
            path,
            actual,
            min,
            max,
        } => {
            let severity = audit_to_severity(abi_level)?;
            Some(Box::new(
                Diagnostic::builder()
                    .rule_id(DYNAMIC_GRAMMAR_ABI_RULE)
                    .path(CONFIG_DIAG_PATH)
                    .span(CONFIG_DIAG_SPAN)
                    .severity(severity)
                    .message(format!(
                        "dynamic grammar `{lang_id}` at `{}` has unsupported Tree-sitter ABI {actual} (expected {min}..={max})",
                        path.display()
                    ))
                    .note("Rebuild the grammar shared library against a compatible Tree-sitter ABI version.")
                    .build(),
            ))
        }
        LibraryLoadError::OpenFailed { path: _, detail: _ }
        | LibraryLoadError::MissingSymbol {
            path: _,
            symbol: _,
            detail: _,
        }
        | LibraryLoadError::NullLanguage { path: _, symbol: _ } => Some(Box::new(
            Diagnostic::builder()
                .rule_id(DYNAMIC_GRAMMAR_LOAD_RULE)
                .path(CONFIG_DIAG_PATH)
                .span(CONFIG_DIAG_SPAN)
                .severity(Severity::Error)
                .message(format!("dynamic grammar `{lang_id}` failed to load: {err}"))
                .build(),
        )),
    }
}

const fn audit_to_severity(level: AuditLevel) -> Option<Severity> {
    match level {
        AuditLevel::Ignore => None,
        AuditLevel::Warn => Some(Severity::Warn),
        AuditLevel::Error => Some(Severity::Error),
    }
}
