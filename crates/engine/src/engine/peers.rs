//! Unchanged peer fragment hydration for `--changed` clone checks.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_core::{
    cache::{DuplicateFragment, EvalCache},
    error::KibanError,
    plan::{DisableConfig, Plan},
};
use kiban_syntax::{
    Parser, Tree,
    dynamic::DynamicGrammarRegistry,
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::{FileSuppressions, collect_suppressions_with_syntax},
    lang::LanguageId,
};

use super::{CheckOptions, duplicates::DuplicateRunner, options::effective_ignore_config};
use crate::{files::FileScope, ignore_eval::discover_and_filter_files};

#[expect(
    clippy::too_many_arguments,
    reason = "hydrates unchanged peer fragments for --changed cross-file clone checks"
)]
pub(super) fn populate_unchanged_fragments(
    repo_root: &Path,
    plan: &Plan,
    options: &CheckOptions,
    runner: &DuplicateRunner,
    dynamic_grammars: &DynamicGrammarRegistry,
    cache: &EvalCache,
    generated_cfg: &GeneratedFilterConfig,
    disable_cfg: &DisableConfig,
    changed_paths: &BTreeSet<String>,
    fragments: &mut BTreeMap<String, Vec<DuplicateFragment>>,
) -> Result<(), KibanError> {
    let active_langs: BTreeSet<LanguageId> = if fragments.is_empty() {
        BTreeSet::new()
    } else {
        changed_paths
            .iter()
            .filter_map(|path| dynamic_grammars.detect_language(Path::new(path), b""))
            .collect()
    };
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
        let Some(lang_id) = dynamic_grammars.detect_language(&file.path, b"") else {
            continue;
        };
        if !active_langs.contains(&lang_id)
            || !duplicate_accepts_lang(runner, &lang_id, &file.display_path)
        {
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
        let Some(grammar) = dynamic_grammars.language_for_id(&lang_id) else {
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(&source, None) else {
            continue;
        };
        let syntax = dynamic_grammars.comment_syntax_for(&lang_id);
        let suppressions = collect_suppressions_with_syntax(
            &file.display_path,
            &tree,
            &source,
            disable_cfg,
            syntax,
        );
        let frags = extract_fragments_for_id(
            runner,
            dynamic_grammars,
            &file.display_path,
            &lang_id,
            &tree,
            &source,
            &suppressions,
        );
        if !frags.is_empty() {
            fragments.insert(file.display_path, frags);
        }
    }
    Ok(())
}

pub(super) fn duplicate_accepts_lang(
    runner: &DuplicateRunner,
    lang: &LanguageId,
    rel_path: &str,
) -> bool {
    match lang {
        LanguageId::Builtin(builtin) => runner.accepts(*builtin, rel_path),
        LanguageId::Dynamic(_) => runner.accepts_dynamic_path(rel_path),
    }
}

pub(super) fn extract_fragments_for_id(
    runner: &DuplicateRunner,
    registry: &DynamicGrammarRegistry,
    rel_path: &str,
    lang: &LanguageId,
    tree: &Tree,
    source: &[u8],
    suppressions: &FileSuppressions,
) -> Vec<DuplicateFragment> {
    match lang {
        LanguageId::Builtin(builtin) => {
            runner.extract(rel_path, *builtin, tree, source, suppressions)
        }
        LanguageId::Dynamic(name) => registry.get(name).map_or_else(Vec::new, |grammar| {
            runner.extract_dynamic(rel_path, grammar, tree, source, suppressions)
        }),
    }
}
