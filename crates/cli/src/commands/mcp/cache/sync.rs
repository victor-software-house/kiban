//! Incremental file sync for cached MCP workspaces.

use std::{collections::BTreeSet, fs, path::Path, sync::Arc, time::UNIX_EPOCH};

use anyhow::Result;
use blake3::Hasher;
use kiban_core::plan::Plan;
#[cfg(all(unix, feature = "mcp-daemon"))]
use kiban_engine::ignore_eval::discover_watch_dirs;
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

#[cfg(all(unix, feature = "mcp-daemon"))]
use super::WatchCoverage;
use super::{DiskFileMeta, FileStamp, WarmWorkspace, WatchTracking};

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
    tracking: WatchTracking,
) -> Result<usize> {
    let config_hash = fragment_config_hash(plan);
    if ws.fragment_config_hash != Some(config_hash) {
        ws.clear_fragments();
        ws.fragment_config_hash = Some(config_hash);
    }

    let (discovered, _audit) = discover_and_filter_files(
        repo_root,
        &plan.repo.generated,
        &plan.ignore,
        &FileScope::All,
    )?;
    #[cfg(all(unix, feature = "mcp-daemon"))]
    let stamps_before: BTreeSet<String> = match tracking {
        WatchTracking::Enabled => ws.stamps.keys().cloned().collect(),
        WatchTracking::Disabled => BTreeSet::new(),
    };
    let mut tools = SyncTools {
        plan,
        gen_cfg: GeneratedFilterConfig::default(),
        idx_cfg: IndexConfig::default(),
        dup_runner: DuplicateRunner::from_plan_or_default(plan).ok(),
        parser: Parser::new(),
    };
    let mut seen = BTreeSet::new();
    let mut refreshed = 0usize;

    for file in &discovered {
        refreshed += sync_one_file(file, &mut tools, ws, &mut seen);
    }

    #[cfg(all(unix, feature = "mcp-daemon"))]
    if tracking == WatchTracking::Enabled {
        refresh_watch_dirs(repo_root, plan, &discovered, &stamps_before, &seen, ws)?;
    }
    #[cfg(not(all(unix, feature = "mcp-daemon")))]
    let _ = tracking;
    ws.stamps.retain(|path, _| seen.contains(path));

    let stale: Vec<String> = ws
        .corpus
        .index
        .entries()
        .filter(|entry| !seen.contains(&entry.path))
        .map(|entry| entry.path.clone())
        .collect();
    if !stale.is_empty() {
        let corpus = Arc::make_mut(&mut ws.corpus);
        for path in stale {
            let _ = corpus.fragments.remove(&path);
            ws.edge_cache.invalidate(&path);
            if corpus.index.remove_file(&path) {
                ws.graph_stale = true;
                refreshed += 1;
            }
        }
    }

    if refreshed > 0
        && let Some(cache_path) = default_index_file(repo_root)
    {
        let _ = ws.corpus.index.save_cache(&cache_path);
    }

    Ok(refreshed)
}

#[cfg(all(unix, feature = "mcp-daemon"))]
const MAX_WATCHED_DIRS: usize = 2_048;

#[cfg(all(unix, feature = "mcp-daemon"))]
fn refresh_watch_dirs(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    stamps_before: &BTreeSet<String>,
    seen: &BTreeSet<String>,
    ws: &mut WarmWorkspace,
) -> Result<()> {
    let mut scan = discover_watch_dirs(
        repo_root,
        &plan.repo.generated,
        &plan.ignore,
        MAX_WATCHED_DIRS,
    )?;
    for file in discovered {
        let mut cursor = file.path.parent();
        while let Some(parent) = cursor {
            if !parent.starts_with(repo_root) {
                break;
            }
            if !scan.dirs.contains(parent) {
                if scan.dirs.len() >= MAX_WATCHED_DIRS {
                    scan.truncated = true;
                    break;
                }
                scan.dirs.insert(parent.to_path_buf());
            }
            if parent == repo_root {
                break;
            }
            cursor = parent.parent();
        }
    }

    let was_truncated = ws.watch_dirs_truncated;
    ws.watch_dirs_truncated = scan.truncated;
    if scan.truncated {
        ws.watch_coverage = WatchCoverage::Overflowed;
    } else if (ws.watch_coverage == WatchCoverage::Complete
        && (scan.dirs != ws.watched_dirs || seen.iter().any(|path| !stamps_before.contains(path))))
        || was_truncated
    {
        ws.watch_coverage = WatchCoverage::Unwatched;
    }
    ws.watched_dirs = scan.dirs;
    Ok(())
}

fn fragment_config_hash(plan: &Plan) -> [u8; 32] {
    let mut hasher = Hasher::new();
    if let Ok(dup_json) = serde_json::to_vec(&plan.overrides.get("duplicates")) {
        hasher.update(&dup_json);
    }
    hasher.update(&[0u8]);
    if let Ok(disable_json) = serde_json::to_vec(&plan.disable_config) {
        hasher.update(&disable_json);
    }
    hasher.update(&[u8::from(plan.is_strict())]);
    *hasher.finalize().as_bytes()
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
            let corpus = Arc::make_mut(&mut ws.corpus);
            corpus.fragments.remove(&file.display_path);
            ws.edge_cache.invalidate(&file.display_path);
            if corpus.index.remove_file(&file.display_path) {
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
    let corpus = Arc::make_mut(&mut ws.corpus);
    if content_state == ContentState::Changed {
        let entry = extract_file_entry(&file.display_path, lang, &tree, bytes, &tools.idx_cfg);
        let delta = corpus.index.upsert_entry(entry);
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
        corpus.fragments.insert(file.display_path.clone(), frags);
    }
    refreshed
}
