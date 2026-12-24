//! Checks and formats one buffer for `kiban lsp` and `kiban fix`.

use std::path::Path;

use kiban_core::diagnostic::{Diagnostic, TextEdit, sort_diagnostics};
use kiban_core::error::KibanError;
use kiban_core::fs_path::is_executable_file;
use kiban_core::plan::{DisableConfig, Plan};
use kiban_core::trust::TrustLevel;
use kiban_syntax::Parser;
use kiban_syntax::generated::{GeneratedFilterConfig, classify_generated};
use kiban_syntax::ignore::{apply_suppressions_with_config, collect_suppressions_with_config};
use kiban_syntax::lang::Language;

use super::duplicates::{DuplicateRunner, is_duplicates_enabled, strip_duplicate_suppressions};
use super::{effective_disable_from_plan, effective_generated_from_plan};
use crate::adapters::{
    ResolvedAdapter, format_with_adapters, format_with_resolved_adapters, run_adapters_on_buffer,
};
use crate::checks::mise_layout::{ScriptMode, evaluate_mise_buffer};
use crate::checks::specs::evaluate_specs_buffer;
use crate::checks::workflow::evaluate_workflow_buffer;
use crate::checks::{Selector, rule_selected};
use crate::fix::apply_text_edits;
use crate::rules::CompiledRules;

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
    let duplicate_runner = DuplicateRunner::from_plan(plan, selectors)?;
    let strip_dup_ignores = is_duplicates_enabled(plan);
    let disable_cfg = effective_disable_from_plan(plan);
    let generated_cfg = effective_generated_from_plan(plan);
    let mut diagnostics = evaluate_tree_sitter_buffer(
        rules,
        duplicate_runner.as_ref(),
        if strip_dup_ignores {
            DuplicateIgnoreMode::StripCrossFile
        } else {
            DuplicateIgnoreMode::KeepAll
        },
        &disable_cfg,
        &generated_cfg,
        rel_path,
        source,
        selectors,
    )?;

    diagnostics.extend(evaluate_workflow_buffer(repo_root, plan, rel_path, source)?);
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
    let diags = evaluate_tree_sitter_buffer(
        rules,
        None,
        DuplicateIgnoreMode::KeepAll,
        &disable_cfg,
        &generated_cfg,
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
    let diags = evaluate_tree_sitter_buffer(
        rules,
        None,
        DuplicateIgnoreMode::KeepAll,
        &disable_cfg,
        &generated_cfg,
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
    reason = "single-buffer evaluation passes explicit rule, filter, and selector context"
)]
fn evaluate_tree_sitter_buffer(
    rules: &CompiledRules,
    duplicate_runner: Option<&DuplicateRunner>,
    dup_ignores: DuplicateIgnoreMode,
    disable_cfg: &DisableConfig,
    generated_cfg: &GeneratedFilterConfig,
    rel_path: &str,
    source: &str,
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    let bytes = source.as_bytes();
    if classify_generated(rel_path, bytes, generated_cfg).is_some() {
        return Ok(Vec::new());
    }
    let Some(lang) = detect_buffer_language(rel_path, source, rules, duplicate_runner, selectors)
    else {
        return Ok(Vec::new());
    };
    let mut parser = Parser::new();
    let Some(grammar) = lang.try_grammar() else {
        return Ok(Vec::new());
    };
    parser.set_language(&grammar).map_err(|err| {
        KibanError::Eval(format!("failed to load {} grammar: {err}", lang.as_key()))
    })?;
    let Some(tree) = parser.parse(bytes, None) else {
        return Err(KibanError::Eval(format!(
            "tree-sitter failed to parse {rel_path}"
        )));
    };
    let mut suppressions = collect_suppressions_with_config(rel_path, &tree, bytes, disable_cfg);
    let mut raw_diags = rules.evaluate_tree(lang, rel_path, &tree, bytes);
    if let Some(runner) = duplicate_runner {
        let mut dup_diags = runner.detect_buffer(rel_path, lang, &tree, bytes);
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
    duplicate_runner: Option<&DuplicateRunner>,
    selectors: &[Selector],
) -> Option<Language> {
    let path = Path::new(rel_path);
    if let Some(lang) = Language::from_path(path) {
        let active = rules.may_match_selectors(lang, selectors)
            || duplicate_runner.is_some_and(|runner| runner.accepts(lang, rel_path));
        return active.then_some(lang);
    }
    let bash_needed = rules.may_match_selectors(Language::Bash, selectors)
        || duplicate_runner.is_some_and(|runner| runner.accepts(Language::Bash, rel_path));
    if path.extension().is_some() || !bash_needed {
        return None;
    }
    Language::from_shebang(source.as_bytes())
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
