//! Checks and formats one buffer for `kiban lsp` and `kiban fix`.

use std::path::Path;

use kiban_core::{
    diagnostic::{Diagnostic, TextEdit, sort_diagnostics},
    error::KibanError,
    fs_path::is_executable_file,
    plan::{DisableConfig, OrganizeImportsConfig, Plan, Severity},
    trust::TrustLevel,
};
use kiban_syntax::{
    Parser,
    dynamic::{DynamicGrammarRegistry, LoadedDynamicGrammar},
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::{apply_suppressions_with_config, collect_suppressions_with_syntax},
    lang::{Language, LanguageId},
};

use super::{
    duplicates::{DuplicateRunner, is_duplicates_enabled, strip_duplicate_suppressions},
    effective_disable_from_plan, effective_generated_from_plan,
    imports::{
        ORGANIZE_IMPORTS_RULE, organize_imports_diagnostic, organize_imports_for_buffer,
        organize_imports_in_tree,
    },
};
use crate::{
    adapters::{
        ResolvedAdapter, format_with_adapters, format_with_resolved_adapters,
        run_adapters_on_buffer,
    },
    checks::{
        Selector,
        mise_layout::{ScriptMode, evaluate_mise_buffer},
        rule_selected,
        specs::evaluate_specs_buffer,
    },
    fix::apply_text_edits,
    rules::CompiledRules,
};

/// Runs only in-process Tree-sitter and native policy checks on one buffer
/// without spawning external Tier 3 tools.
///
/// # Errors
///
/// Returns [`KibanError`] if a grammar or internal regex fails to load.
pub fn evaluate_in_process_buffer(
    repo_root: &Path,
    plan: &Plan,
    rules: &CompiledRules,
    rel_path: &str,
    source: &str,
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    evaluate_in_process_buffer_with_grammars(
        repo_root,
        plan,
        rules,
        &DynamicGrammarRegistry::empty(),
        rel_path,
        source,
        selectors,
    )
}

/// Runs in-process Tree-sitter and native policy checks on one buffer using
/// both built-in languages and any dynamic grammars loaded in `registry`.
///
/// # Errors
///
/// Returns [`KibanError`] if a grammar or internal regex fails to load.
pub fn evaluate_in_process_buffer_with_grammars(
    repo_root: &Path,
    plan: &Plan,
    rules: &CompiledRules,
    registry: &DynamicGrammarRegistry,
    rel_path: &str,
    source: &str,
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    let duplicate_runner = DuplicateRunner::from_plan(plan, selectors)?;
    let strip_dup_ignores = is_duplicates_enabled(plan);
    let disable_cfg = effective_disable_from_plan(plan);
    let generated_cfg = effective_generated_from_plan(plan);
    let organize_cfg = plan.resolve_imports_config()?.organize;
    let organize_severity = if plan.is_strict() { Severity::Error } else { Severity::Warn };
    let mut diagnostics = evaluate_tree_sitter_buffer(
        rules,
        registry,
        duplicate_runner.as_ref(),
        if strip_dup_ignores {
            DuplicateIgnoreMode::StripCrossFile
        } else {
            DuplicateIgnoreMode::KeepAll
        },
        &disable_cfg,
        &generated_cfg,
        &organize_cfg,
        organize_severity,
        rel_path,
        source,
        selectors,
    )?;

    let script_mode = script_mode_for_path(repo_root, rel_path, source);
    diagnostics.extend(evaluate_mise_buffer(plan, rel_path, source, script_mode)?);
    diagnostics.extend(evaluate_specs_buffer(plan, rel_path, source)?);

    diagnostics.retain(|diag| rule_selected(plan, selectors, &diag.rule_id));
    sort_diagnostics(&mut diagnostics);
    Ok(diagnostics)
}

/// Runs in-process rules, native checks, and Tier 3 tools on one buffer.
///
/// # Errors
///
/// Returns [`KibanError`] if a grammar, regex, or tool config fails to load.
#[expect(
    clippy::too_many_arguments,
    reason = "single-buffer evaluation takes explicit context without hidden globals"
)]
pub fn evaluate_buffer(
    repo_root: &Path,
    plan: &Plan,
    rules: &CompiledRules,
    rel_path: &str,
    source: &str,
    selectors: &[Selector],
    trust_level: TrustLevel,
    cache_dir: Option<&Path>,
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut diagnostics =
        evaluate_in_process_buffer(repo_root, plan, rules, rel_path, source, selectors)?;

    diagnostics.extend(run_adapters_on_buffer(
        repo_root,
        plan,
        rel_path,
        source,
        selectors,
        trust_level,
        cache_dir,
    )?);

    sort_diagnostics(&mut diagnostics);
    Ok(diagnostics)
}

/// Formats one buffer with quick-fixes and active Tier 3 tools.
///
/// Returns `Ok(Some(text))` when the text changed, or `Ok(None)` when it did
/// not change.
///
/// # Errors
///
/// Returns [`KibanError`] if parsing or tool setup fails.
pub fn format_buffer(
    repo_root: &Path,
    plan: &Plan,
    rules: &CompiledRules,
    rel_path: &str,
    source: &str,
    trust_level: TrustLevel,
    cache_dir: Option<&Path>,
) -> Result<Option<String>, KibanError> {
    let mut current = source.to_owned();
    let mut changed = false;

    let disable_cfg = effective_disable_from_plan(plan);
    let generated_cfg = effective_generated_from_plan(plan);
    let organize_cfg = plan.resolve_imports_config()?.organize;
    if organize_cfg.enabled
        && let Some(outcome) = organize_imports_for_buffer(rel_path, &current, &organize_cfg)?
    {
        current = outcome.file_plan.apply_to_str(&current)?;
        changed = true;
    }

    let disabled_organize = OrganizeImportsConfig::default();
    let empty_registry = DynamicGrammarRegistry::empty();
    let diags = evaluate_tree_sitter_buffer(
        rules,
        &empty_registry,
        None,
        DuplicateIgnoreMode::KeepAll,
        &disable_cfg,
        &generated_cfg,
        &disabled_organize,
        Severity::Warn,
        rel_path,
        &current,
        &[],
    )?;
    let edits: Vec<&TextEdit> = diags.iter().filter_map(|diag| diag.fix.as_ref()).collect();
    if let Some(fixed) = apply_text_edits(&current, &edits) {
        current = fixed;
        changed = true;
    }

    if let Some(formatted) =
        format_with_adapters(repo_root, plan, rel_path, &current, trust_level, cache_dir)?
        && formatted != current
    {
        current = formatted;
        changed = true;
    }

    Ok(changed.then_some(current))
}

/// Formats one buffer with quick-fixes and pre-resolved Tier 3 formatters.
///
/// Returns `Ok(Some(text))` when the text changed, or `Ok(None)` when it did
/// not change.
///
/// # Errors
///
/// Returns [`KibanError`] if Tree-sitter parsing fails.
pub fn format_buffer_with_adapters(
    repo_root: &Path,
    plan: &Plan,
    rules: &CompiledRules,
    adapters: &[ResolvedAdapter],
    rel_path: &str,
    source: &str,
) -> Result<Option<String>, KibanError> {
    let mut current = source.to_owned();
    let mut changed = false;

    let disable_cfg = effective_disable_from_plan(plan);
    let generated_cfg = effective_generated_from_plan(plan);
    let organize_cfg = plan.resolve_imports_config()?.organize;
    if organize_cfg.enabled
        && let Some(outcome) = organize_imports_for_buffer(rel_path, &current, &organize_cfg)?
    {
        current = outcome.file_plan.apply_to_str(&current)?;
        changed = true;
    }

    let disabled_organize = OrganizeImportsConfig::default();
    let empty_registry = DynamicGrammarRegistry::empty();
    let diags = evaluate_tree_sitter_buffer(
        rules,
        &empty_registry,
        None,
        DuplicateIgnoreMode::KeepAll,
        &disable_cfg,
        &generated_cfg,
        &disabled_organize,
        Severity::Warn,
        rel_path,
        &current,
        &[],
    )?;
    let edits: Vec<&TextEdit> = diags.iter().filter_map(|diag| diag.fix.as_ref()).collect();
    if let Some(fixed) = apply_text_edits(&current, &edits) {
        current = fixed;
        changed = true;
    }

    if let Some(formatted) =
        format_with_resolved_adapters(repo_root, plan, adapters, rel_path, &current)
        && formatted != current
    {
        current = formatted;
        changed = true;
    }

    Ok(changed.then_some(current))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DuplicateIgnoreMode {
    KeepAll,
    StripCrossFile,
}

#[expect(
    clippy::too_many_arguments,
    reason = "single-buffer evaluation passes explicit rule, grammar, filter, and selector context"
)]
fn evaluate_tree_sitter_buffer(
    rules: &CompiledRules,
    registry: &DynamicGrammarRegistry,
    duplicate_runner: Option<&DuplicateRunner>,
    dup_ignores: DuplicateIgnoreMode,
    disable_cfg: &DisableConfig,
    generated_cfg: &GeneratedFilterConfig,
    organize_cfg: &OrganizeImportsConfig,
    organize_severity: Severity,
    rel_path: &str,
    source: &str,
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    let bytes = source.as_bytes();
    let Some((lang, grammar)) = classify_generated(rel_path, bytes, generated_cfg)
        .is_none()
        .then(|| {
            detect_buffer_language(
                rel_path,
                source,
                rules,
                registry,
                duplicate_runner,
                organize_cfg,
                selectors,
            )
        })
        .flatten()
        .and_then(|lang| {
            registry
                .language_for_id(&lang)
                .map(|grammar| (lang, grammar))
        })
    else {
        return Ok(Vec::new());
    };
    let mut parser = Parser::new();
    parser
        .set_language(&grammar)
        .map_err(|err| KibanError::grammar(lang.as_key(), err))?;
    let tree = parser
        .parse(bytes, None)
        .ok_or_else(|| KibanError::operation("tree-sitter parse", rel_path))?;
    let syntax = registry.comment_syntax_for(&lang);
    let mut suppressions =
        collect_suppressions_with_syntax(rel_path, &tree, bytes, disable_cfg, syntax);
    let mut raw_diags = rules.evaluate_tree_for_id(&lang, rel_path, &tree, bytes);
    if organize_cfg.enabled
        && let LanguageId::Builtin(builtin) = lang
        && let Some(outcome) =
            organize_imports_in_tree(builtin, rel_path, &tree, source, organize_cfg)?
    {
        raw_diags.push(organize_imports_diagnostic(
            rel_path,
            source,
            &outcome,
            organize_severity,
        ));
    }
    if let Some(runner) = duplicate_runner {
        let mut dup_diags = match &lang {
            LanguageId::Builtin(builtin) => runner.detect_buffer(rel_path, *builtin, &tree, bytes),
            LanguageId::Dynamic(name) => registry.get(name).map_or_else(Vec::new, |loaded| {
                runner.detect_buffer_dynamic(rel_path, loaded, &tree, bytes)
            }),
        };
        dup_diags.retain(|diag| {
            !suppressions.entries.iter().any(|entry| {
                entry.covers_line(diag.span.line)
                    && entry.rule_ids.iter().any(|id| id == &diag.rule_id)
            })
        });
        raw_diags.extend(dup_diags);
    }
    if dup_ignores == DuplicateIgnoreMode::StripCrossFile {
        strip_duplicate_suppressions(&mut suppressions);
    }
    Ok(apply_suppressions_with_config(
        rel_path,
        &suppressions,
        raw_diags,
        disable_cfg,
    ))
}

fn detect_buffer_language(
    rel_path: &str,
    source: &str,
    rules: &CompiledRules,
    registry: &DynamicGrammarRegistry,
    duplicate_runner: Option<&DuplicateRunner>,
    organize_cfg: &OrganizeImportsConfig,
    selectors: &[Selector],
) -> Option<LanguageId> {
    let path = Path::new(rel_path);
    let organize_active = organize_cfg.enabled
        && (selectors.is_empty()
            || selectors
                .iter()
                .any(|sel| sel.matches_id(ORGANIZE_IMPORTS_RULE)));
    let detected = Language::from_path(path)
        .map(LanguageId::Builtin)
        .or_else(|| {
            registry
                .detect_path(path)
                .map(LoadedDynamicGrammar::language_id)
        });

    if let Some(lang_id) = detected {
        let active = match &lang_id {
            LanguageId::Builtin(lang) => {
                rules.may_match_selectors_for_id(&lang_id, selectors)
                    || duplicate_runner.is_some_and(|runner| runner.accepts(*lang, rel_path))
                    || (organize_active
                        && matches!(
                            lang,
                            Language::TypeScript
                                | Language::Tsx
                                | Language::Rust
                                | Language::Go
                                | Language::Swift
                                | Language::Luau
                        ))
            }
            LanguageId::Dynamic(_) => {
                rules.may_match_selectors_for_id(&lang_id, selectors)
                    || duplicate_runner.is_some_and(|runner| runner.accepts_dynamic_path(rel_path))
            }
        };
        return active.then_some(lang_id);
    }

    let bash_needed = path.extension().is_none()
        && (rules.may_match_selectors(Language::Bash, selectors)
            || duplicate_runner.is_some_and(|runner| runner.accepts(Language::Bash, rel_path)));
    bash_needed
        .then(|| Language::from_shebang(source.as_bytes()).map(LanguageId::Builtin))
        .flatten()
}

fn script_mode_for_path(repo_root: &Path, rel_path: &str, source: &str) -> ScriptMode {
    let full = repo_root.join(rel_path);
    if is_executable_file(&full) {
        return ScriptMode::Executable;
    }
    if rel_path.starts_with("mise-tasks/") && source.starts_with("#!") {
        return ScriptMode::Executable;
    }
    ScriptMode::NotExecutable
}
