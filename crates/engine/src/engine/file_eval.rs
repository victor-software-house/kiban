//! Per-file parsing, cache lookup, and rule pass helpers.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::Path,
};

use kiban_core::{
    cache::{DuplicateFragment, EvalCache, FileStructureSummary},
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{DisableConfig, OrganizeImportsConfig, Severity},
};
use kiban_syntax::{
    Parser, Tree,
    dynamic::{DynamicGrammarRegistry, LoadedDynamicGrammar},
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::{apply_suppressions_with_config, collect_suppressions_with_syntax},
    lang::{Language, LanguageId},
};

use super::{
    duplicates::{DuplicateRunner, strip_duplicate_suppressions},
    imports::{
        ORGANIZE_IMPORTS_RULE, maybe_organize_imports_diagnostic, supports_import_organization,
    },
    options::{DuplicateMode, StructureMode},
    peers::{duplicate_accepts_lang, extract_fragments_for_id},
};
use crate::{
    checks::Selector,
    files::DiscoveredFile,
    rules::CompiledRules,
    structure::summarize_rust_file,
    task_queue::{
        SuppressionSite, collect_inline_suppression_sites, source_may_contain_suppression,
    },
};

const SHEBANG_PEEK_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskScanMode {
    Disabled,
    Enabled,
}

pub(super) struct FileOutcome {
    pub(super) display_path: String,
    pub(super) blake3: String,
    pub(super) diagnostics: Vec<Diagnostic>,
    pub(super) structure: Option<FileStructureSummary>,
    pub(super) duplicates: Option<Vec<DuplicateFragment>>,
    pub(super) inline_suppressions: Vec<SuppressionSite>,
    pub(super) timings: BTreeMap<String, u64>,
    pub(super) hit_cache: bool,
}

pub(super) struct FileEvalContext<'a> {
    pub(super) rules: &'a CompiledRules,
    pub(super) dynamic_grammars: &'a DynamicGrammarRegistry,
    pub(super) selectors: &'a [Selector],
    pub(super) structure_mode: StructureMode,
    pub(super) duplicate_mode: DuplicateMode,
    pub(super) duplicate_runner: Option<&'a DuplicateRunner>,
    pub(super) organize_cfg: &'a OrganizeImportsConfig,
    pub(super) organize_severity: Severity,
    pub(super) task_scan_mode: TaskScanMode,
    pub(super) cache: &'a EvalCache,
    pub(super) generated_cfg: &'a GeneratedFilterConfig,
    pub(super) disable_cfg: &'a DisableConfig,
    pub(super) timings: bool,
}

fn try_cached_outcome(
    ctx: &FileEvalContext<'_>,
    file: &DiscoveredFile,
    lang: &LanguageId,
    digest: &str,
) -> Option<FileOutcome> {
    if ctx.timings {
        return None;
    }
    let cached = ctx.cache.lookup_full(&file.display_path, digest)?;
    let needs_summary = *lang == Language::Rust && ctx.structure_mode == StructureMode::Enabled;
    let needs_dups = ctx
        .duplicate_runner
        .is_some_and(|r| duplicate_accepts_lang(r, lang, &file.display_path));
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

pub(super) fn evaluate_one_file(
    parser: &mut Parser,
    file: &DiscoveredFile,
    ctx: &FileEvalContext<'_>,
) -> Result<Option<FileOutcome>, KibanError> {
    let Some((lang, grammar)) = detect_active_language(&file.path, &file.display_path, ctx)?
        .and_then(|lang| {
            ctx.dynamic_grammars
                .language_for_id(&lang)
                .map(|grammar| (lang, grammar))
        })
    else {
        return Ok(None);
    };

    let source = fs::read(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
    if classify_generated(&file.display_path, &source, ctx.generated_cfg).is_some() {
        Ok(None)
    } else {
        let digest = blake3::hash(&source).to_hex().to_string();
        let outcome = if let Some(mut cached) = try_cached_outcome(ctx, file, &lang, &digest) {
            if ctx.task_scan_mode == TaskScanMode::Enabled
                && source_may_contain_suppression(&source, &ctx.disable_cfg.prefix)
            {
                parser
                    .set_language(&grammar)
                    .map_err(|err| KibanError::grammar(lang.as_key(), err))?;
                if let Some(tree) = parser.parse(&source, None) {
                    let comment_syntax = ctx.dynamic_grammars.comment_syntax_for(&lang);
                    let sup = collect_suppressions_with_syntax(
                        &file.display_path,
                        &tree,
                        &source,
                        ctx.disable_cfg,
                        comment_syntax,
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
            evaluate_parsed_file(ctx, file, &lang, &tree, &source, digest)
        };

        Ok(Some(outcome))
    }
}

fn evaluate_parsed_file(
    ctx: &FileEvalContext<'_>,
    file: &DiscoveredFile,
    lang: &LanguageId,
    tree: &Tree,
    source: &[u8],
    digest: String,
) -> FileOutcome {
    let structure = (*lang == Language::Rust && ctx.structure_mode == StructureMode::Enabled)
        .then(|| summarize_rust_file(&file.display_path, tree, source));
    let comment_syntax = ctx.dynamic_grammars.comment_syntax_for(lang);
    let mut suppressions = collect_suppressions_with_syntax(
        &file.display_path,
        tree,
        source,
        ctx.disable_cfg,
        comment_syntax,
    );
    let inline_suppressions = if ctx.task_scan_mode == TaskScanMode::Enabled {
        collect_inline_suppression_sites(&file.display_path, &suppressions)
    } else {
        Vec::new()
    };
    let duplicates = ctx
        .duplicate_runner
        .filter(|runner| duplicate_accepts_lang(runner, lang, &file.display_path))
        .map(|runner| {
            extract_fragments_for_id(
                runner,
                ctx.dynamic_grammars,
                &file.display_path,
                lang,
                tree,
                source,
                &suppressions,
            )
        });
    if ctx.duplicate_mode == DuplicateMode::Enabled {
        strip_duplicate_suppressions(&mut suppressions);
    }
    let (mut raw_diags, timings) = if ctx.timings {
        ctx.rules
            .evaluate_tree_timed_for_id(lang, &file.display_path, tree, source)
    } else {
        (
            ctx.rules
                .evaluate_tree_for_id(lang, &file.display_path, tree, source),
            BTreeMap::new(),
        )
    };
    if let LanguageId::Builtin(builtin) = lang
        && let Some(diag) = maybe_organize_imports_diagnostic(
            *builtin,
            &file.display_path,
            tree,
            source,
            ctx.organize_cfg,
            ctx.organize_severity,
        )
    {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportOrganizeState {
    Inactive,
    Active,
}

struct ShebangPeek {
    buf: [u8; SHEBANG_PEEK_BYTES],
    len: usize,
}

impl ShebangPeek {
    #[cfg(test)]
    fn from_bytes(bytes: &[u8]) -> Self {
        let len = bytes.len().min(SHEBANG_PEEK_BYTES);
        let mut buf = [0u8; SHEBANG_PEEK_BYTES];
        if let Some(dst) = buf.get_mut(..len)
            && let Some(src) = bytes.get(..len)
        {
            dst.copy_from_slice(src);
        }
        Self { buf, len }
    }

    fn as_bytes(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or_default()
    }
}

fn is_builtin_language_active(
    lang: Language,
    display_path: &str,
    organize_state: ImportOrganizeState,
    ctx: &FileEvalContext<'_>,
) -> bool {
    let lang_id = LanguageId::Builtin(lang);
    ctx.task_scan_mode == TaskScanMode::Enabled
        || ctx
            .rules
            .may_match_selectors_for_id(&lang_id, ctx.selectors)
        || (lang == Language::Rust && ctx.structure_mode == StructureMode::Enabled)
        || ctx
            .duplicate_runner
            .is_some_and(|runner| runner.accepts(lang, display_path))
        || (organize_state == ImportOrganizeState::Active && supports_import_organization(lang))
}

fn read_shebang_peek(path: &Path) -> Result<ShebangPeek, KibanError> {
    let mut handle = File::open(path).map_err(|err| KibanError::io(path, err))?;
    let mut buf = [0u8; SHEBANG_PEEK_BYTES];
    let len = handle
        .read(&mut buf)
        .map_err(|err| KibanError::io(path, err))?;
    Ok(ShebangPeek { buf, len })
}

fn detect_active_language(
    path: &Path,
    display_path: &str,
    ctx: &FileEvalContext<'_>,
) -> Result<Option<LanguageId>, KibanError> {
    detect_active_language_with_peek(path, display_path, ctx, || read_shebang_peek(path))
}

fn detect_active_language_with_peek<F>(
    path: &Path,
    display_path: &str,
    ctx: &FileEvalContext<'_>,
    peek_shebang: F,
) -> Result<Option<LanguageId>, KibanError>
where
    F: FnOnce() -> Result<ShebangPeek, KibanError>,
{
    let organize_state = if ctx.organize_cfg.enabled
        && (ctx.selectors.is_empty()
            || ctx
                .selectors
                .iter()
                .any(|sel| sel.matches_id(ORGANIZE_IMPORTS_RULE)))
    {
        ImportOrganizeState::Active
    } else {
        ImportOrganizeState::Inactive
    };
    let detected = Language::from_path(path)
        .map(LanguageId::Builtin)
        .or_else(|| {
            ctx.dynamic_grammars
                .detect_path(path)
                .map(LoadedDynamicGrammar::language_id)
        });

    if let Some(lang_id) = detected {
        let active = match &lang_id {
            LanguageId::Builtin(lang) => {
                is_builtin_language_active(*lang, display_path, organize_state, ctx)
            }
            LanguageId::Dynamic(_) => {
                ctx.task_scan_mode == TaskScanMode::Enabled
                    || ctx
                        .rules
                        .may_match_selectors_for_id(&lang_id, ctx.selectors)
                    || ctx
                        .duplicate_runner
                        .is_some_and(|runner| runner.accepts_dynamic_path(display_path))
            }
        };
        Ok(active.then_some(lang_id))
    } else {
        let shebang_needed = Language::SHEBANG_LANGUAGES
            .iter()
            .any(|lang| is_builtin_language_active(*lang, display_path, organize_state, ctx));
        if path.extension().is_some() || !shebang_needed {
            return Ok(None);
        }
        let peek = peek_shebang()?;
        Ok(Language::from_shebang(peek.as_bytes())
            .filter(|lang| is_builtin_language_active(*lang, display_path, organize_state, ctx))
            .map(LanguageId::Builtin))
    }
}

#[cfg(test)]
mod tests;
