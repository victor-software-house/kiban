//! Incremental file sync for cached MCP workspaces.

use std::{collections::BTreeSet, fs, path::Path, time::UNIX_EPOCH};

use anyhow::Result;
use kiban_core::plan::Plan;
use kiban_engine::{
    duplicates::DuplicateRunner,
    files::{DiscoveredFile, FileScope},
    ignore_eval::discover_and_filter_files,
};
use kiban_index::{IndexConfig, default_index_file, extract_file_entry};
use kiban_syntax::{
    Parser,
    generated::{GeneratedFilterConfig, classify_generated},
    ignore::collect_suppressions_with_config,
    lang::Language,
};

use super::{DiskFileMeta, FileStamp, WarmWorkspace};

struct SyncTools<'a> {
    plan: &'a Plan,
    gen_cfg: GeneratedFilterConfig,
    idx_cfg: IndexConfig,
    dup_runner: Option<DuplicateRunner>,
    parser: Parser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FragmentState {
    Ready,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentState {
    Same,
    Changed,
}

pub(super) fn sync_warm_workspace(
    repo_root: &Path,
    plan: &Plan,
    ws: &mut WarmWorkspace,
) -> Result<usize> {
    let (discovered, _audit) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &plan.ignore,
        &FileScope::All,
    )?;
    let mut tools = SyncTools {
        plan,
        gen_cfg: GeneratedFilterConfig::default(),
        idx_cfg: IndexConfig::default(),
        dup_runner: DuplicateRunner::from_plan_or_default(plan).ok(),
        parser: Parser::new(),
    };
    let mut seen = BTreeSet::new();
    let mut refreshed = 0usize;

    for file in discovered {
        refreshed += sync_one_file(&file, &mut tools, ws, &mut seen);
    }

    let stale: Vec<String> = ws
        .corpus
        .index
        .entries()
        .filter(|entry| !seen.contains(&entry.path))
        .map(|entry| entry.path.clone())
        .collect();
    for path in stale {
        let _ = ws.stamps.remove(&path);
        let _ = ws.corpus.fragments.remove(&path);
        ws.edge_cache.invalidate(&path);
        if ws.corpus.index.remove_file(&path) {
            ws.graph_stale = true;
            refreshed += 1;
        }
    }

    if refreshed > 0
        && let Some(cache_path) = default_index_file(repo_root)
    {
        let _ = ws.corpus.index.save_cache(&cache_path);
    }

    Ok(refreshed)
}

fn sync_one_file(
    file: &DiscoveredFile,
    tools: &mut SyncTools<'_>,
    ws: &mut WarmWorkspace,
    seen: &mut BTreeSet<String>,
) -> usize {
    let Some(lang) = Language::from_path(&file.path).filter(|lang| lang.is_code_language()) else {
        return 0;
    };
    seen.insert(file.display_path.clone());

    let frag_state =
        if tools.dup_runner.is_none() || ws.corpus.fragments.contains_key(&file.display_path) {
            FragmentState::Ready
        } else {
            FragmentState::Missing
        };
    let loaded = fs::metadata(&file.path)
        .ok()
        .map(|meta| DiskFileMeta {
            mtime_nanos: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos()),
            len: meta.len(),
        })
        .filter(|disk| {
            let stamp_fresh = ws.stamps.get(&file.display_path).is_some_and(|prev| {
                prev.disk == *disk
                    && ws.corpus.index.get_by_path(&file.display_path).is_some()
                    && frag_state == FragmentState::Ready
            });
            !stamp_fresh
        })
        .and_then(|disk| fs::read(&file.path).ok().map(|bytes| (disk, bytes)));

    match loaded {
        Some((disk, bytes)) => {
            sync_loaded_file_bytes(file, lang, &bytes, disk, frag_state, tools, ws)
        }
        None => 0,
    }
}

fn sync_loaded_file_bytes(
    file: &DiscoveredFile,
    lang: Language,
    bytes: &[u8],
    disk: DiskFileMeta,
    frag_state: FragmentState,
    tools: &mut SyncTools<'_>,
    ws: &mut WarmWorkspace,
) -> usize {
    let hash = *blake3::hash(bytes).as_bytes();
    let content_state = if ws
        .corpus
        .index
        .get_by_path(&file.display_path)
        .is_some_and(|existing| existing.content_hash == hash)
    {
        ContentState::Same
    } else {
        ContentState::Changed
    };
    ws.stamps
        .insert(file.display_path.clone(), FileStamp { disk, hash });
    match (
        content_state,
        frag_state,
        classify_generated(&file.display_path, bytes, &tools.gen_cfg).is_some(),
    ) {
        (ContentState::Same, FragmentState::Ready, _) => 0,
        (_, _, true) => {
            ws.corpus.fragments.remove(&file.display_path);
            ws.edge_cache.invalidate(&file.display_path);
            if ws.corpus.index.remove_file(&file.display_path) {
                ws.graph_stale = true;
                1
            } else {
                0
            }
        }
        (_, _, false) => parse_and_upsert_file(file, lang, bytes, content_state, tools, ws),
    }
}

fn parse_and_upsert_file(
    file: &DiscoveredFile,
    lang: Language,
    bytes: &[u8],
    content_state: ContentState,
    tools: &mut SyncTools<'_>,
    ws: &mut WarmWorkspace,
) -> usize {
    let Some(tree) = tools
        .parser
        .set_language(&lang.grammar())
        .ok()
        .and_then(|()| tools.parser.parse(bytes, None))
    else {
        return 0;
    };
    let mut refreshed = 0usize;
    if content_state == ContentState::Changed {
        let entry = extract_file_entry(&file.display_path, lang, &tree, bytes, &tools.idx_cfg);
        let delta = ws.corpus.index.upsert_entry(entry);
        if delta.stub_changed {
            ws.graph_stale = true;
        }
        ws.edge_cache.invalidate(&file.display_path);
        refreshed = 1;
    }
    if let Some(runner) = tools.dup_runner.as_ref() {
        let suppressions = collect_suppressions_with_config(
            &file.display_path,
            &tree,
            bytes,
            &tools.plan.disable_config,
        );
        let frags = runner.extract(&file.display_path, lang, &tree, bytes, &suppressions);
        ws.corpus.fragments.insert(file.display_path.clone(), frags);
    }
    refreshed
}
