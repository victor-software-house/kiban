//! Incremental disk-backed [`WorkspaceIndex`] loader shared by `kiban map`
//! and `kiban preflight`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::Result;
use kiban_core::pack::CompositePackSource;
use kiban_core::plan::Plan;
use kiban_engine::files::{FileScope, discover_files};
use kiban_engine::ignore_eval::filter_ignored_paths;
use kiban_index::{IndexConfig, WorkspaceIndex, default_index_file, extract_file_entry};
use kiban_luau::loader::has_config;
use kiban_luau::sandbox::evaluate_plan;
use kiban_map::CacheWarmth;
use kiban_syntax::Parser;
use kiban_syntax::generated::{GeneratedFilterConfig, classify_generated};
use kiban_syntax::lang::Language;

/// Loads the Phase 1 [`Plan`] if a repo config exists, or returns defaults.
pub(crate) fn load_plan_or_default(repo_root: &Path) -> Result<Plan> {
    if has_config(repo_root) {
        let pack_source = CompositePackSource::for_repo(repo_root);
        Ok(evaluate_plan(repo_root, &pack_source)?)
    } else {
        Ok(Plan::default())
    }
}

/// Loads or refreshes the cached [`WorkspaceIndex`] for `repo_root`.
///
/// Unchanged files (matching `BLAKE3` content hash) skip Tree-sitter parsing
/// completely so warm `kiban map` and `kiban preflight` runs stay sub-30 ms.
pub(crate) fn load_or_refresh_index(
    repo_root: &Path,
    plan: &Plan,
) -> Result<(WorkspaceIndex, CacheWarmth)> {
    let cache_path = default_index_file(repo_root);
    let mut index = cache_path
        .as_deref()
        .map_or_else(WorkspaceIndex::new, WorkspaceIndex::load_cache);
    let warmth = if index.is_empty() { CacheWarmth::Cold } else { CacheWarmth::Warm };

    let discovered = discover_files(repo_root, &plan.repo.generated, &FileScope::All)?;
    let rel_paths: Vec<String> = discovered
        .iter()
        .map(|file| file.display_path.clone())
        .collect();
    let (ignored_flags, _audit) = filter_ignored_paths(&rel_paths, &plan.ignore)?;
    let gen_cfg = GeneratedFilterConfig::default();
    let idx_cfg = IndexConfig::default();

    let mut seen_paths = BTreeSet::new();
    let mut dirty = false;
    let mut parser = Parser::new();

    for (file, ignored) in discovered.into_iter().zip(ignored_flags) {
        if ignored {
            continue;
        }
        let Some(lang) = Language::from_path(&file.path) else {
            continue;
        };
        if !is_code_language(lang) {
            continue;
        }
        seen_paths.insert(file.display_path.clone());

        let Ok(bytes) = fs::read(&file.path) else {
            continue;
        };
        let hash = *blake3::hash(&bytes).as_bytes();
        if index
            .get_by_path(&file.display_path)
            .is_some_and(|existing| existing.content_hash == hash)
        {
            continue;
        }
        if classify_generated(&file.display_path, &bytes, &gen_cfg).is_some() {
            if index.remove_file(&file.display_path) {
                dirty = true;
            }
            continue;
        }
        if parser.set_language(&lang.grammar()).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(&bytes, None) {
            let entry = extract_file_entry(&file.display_path, lang, &tree, &bytes, &idx_cfg);
            let _ = index.upsert_entry(entry);
            dirty = true;
        }
    }

    let stale: Vec<String> = index
        .entries()
        .filter(|entry| !seen_paths.contains(&entry.path))
        .map(|entry| entry.path.clone())
        .collect();
    for path in stale {
        if index.remove_file(&path) {
            dirty = true;
        }
    }

    if dirty && let Some(path) = cache_path.as_deref() {
        let _ = index.save_cache(path);
    }

    Ok((index, warmth))
}

const fn is_code_language(lang: Language) -> bool {
    matches!(
        lang,
        Language::Rust
            | Language::TypeScript
            | Language::Tsx
            | Language::Go
            | Language::Swift
            | Language::Bash
            | Language::Luau
            | Language::Nix
    )
}
