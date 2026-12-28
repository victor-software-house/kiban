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
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{AuditLevel, DynamicGrammarSpec, GrammarsConfig, Severity, current_platform_key},
};
use tree_sitter::Language as TsLanguage;

use self::{
    loader::{LibraryLoadError, load_ts_language},
    sha256::sha256_file_hex,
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
        if config.disable_dynamic || config.dynamic.is_empty() {
            return DynamicLoadReport::default();
        }

        if policy == DynamicLoadPolicy::RequireTrust {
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
        if let Some(builtin) = Language::from_path(path) {
            return Some(LanguageId::Builtin(builtin));
        }
        if let Some(dynamic) = self.detect_path(path) {
            return Some(dynamic.language_id());
        }
        Language::from_shebang(source).map(LanguageId::Builtin)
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
        if let Some(builtin) = Language::from_key(key) {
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
    let Some(raw_lib) = spec.library.resolve_for_platform(platform_key) else {
        return Err(missing_diagnostic(
            config.on_missing,
            lang_id,
            &format!("no library entry configured for platform `{platform_key}`"),
        ));
    };

    let Some(resolved_path) = resolve_library_path(repo_root, &config.search_paths, raw_lib) else {
        return Err(missing_diagnostic(
            config.on_missing,
            lang_id,
            &format!("library `{raw_lib}` not found in explicit path or configured search_paths"),
        ));
    };

    if let Some(expected_hash) = spec.sha256.as_deref() {
        verify_sha256(lang_id, &resolved_path, expected_hash)?;
    }

    let symbol = spec.effective_symbol(lang_id);
    let validated = load_ts_language(&resolved_path, &symbol)
        .map_err(|err| map_load_error(config.on_abi_mismatch, lang_id, &err))?;

    Ok(LoadedDynamicGrammar {
        id: lang_id.to_owned(),
        library_path: resolved_path,
        symbol,
        spec: spec.clone(),
        abi_version: validated.abi_version,
        language: validated.language,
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
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    if raw_lib.contains('/') || raw_lib.contains('\\') {
        let joined = repo_root.join(candidate);
        return joined.is_file().then_some(joined);
    }
    for dir in search_paths {
        let base = Path::new(dir);
        let full = if base.is_absolute() {
            base.join(raw_lib)
        } else {
            repo_root.join(base).join(raw_lib)
        };
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

fn verify_sha256(
    lang_id: &str,
    path: &Path,
    expected: &str,
) -> Result<(), Option<Box<Diagnostic>>> {
    let actual = sha256_file_hex(path).map_err(|err| {
        Some(Box::new(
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
        ))
    })?;
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(Some(Box::new(
            Diagnostic::builder()
                .rule_id(DYNAMIC_GRAMMAR_HASH_RULE)
                .path(CONFIG_DIAG_PATH)
                .span(CONFIG_DIAG_SPAN)
                .severity(Severity::Error)
                .message(format!(
                    "dynamic grammar `{lang_id}` sha256 mismatch for `{}`: expected {expected}, got {actual}",
                    path.display()
                ))
                .note("Update `sha256` in `.kiban/init.luau` or verify the library binary before loading.")
                .build(),
        )));
    }
    Ok(())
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
