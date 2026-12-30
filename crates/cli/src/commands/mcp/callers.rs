//! Scoped caller lookup and cached drift-neighborhood expansion for
//! `kiban_callers`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use anyhow::{Result, anyhow};
use kiban_arch::{
    ArchConfig, DriftConfig, FileCallSiteExtraction, OutlierFinding, detect_call_site_outliers,
    extract_file_call_sites, finalize_extracted_call_bags,
};
use kiban_core::plan::Plan;
use kiban_index::{FileIndexEntry, SymbolRole, WorkspaceIndex};
use serde::Serialize;
use serde_json::{Value, json};

use super::{McpConfig, tools::usize_arg};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CallSiteCacheKey {
    repo_root: PathBuf,
    path: String,
    include_tests: bool,
}

#[derive(Debug, Clone)]
struct CachedCallSiteEntry {
    content_hash: [u8; 32],
    extraction: Option<FileCallSiteExtraction>,
}

/// Content-hash-keyed cache of AST-extracted per-file call-site graphs shared
/// across `kiban_callers` invocations inside one [`super::SymbolicMcpServer`].
#[derive(Debug, Default)]
pub(super) struct DriftCallSiteCache {
    entries: Mutex<BTreeMap<CallSiteCacheKey, CachedCallSiteEntry>>,
}

impl DriftCallSiteCache {
    fn get_or_extract(
        &self,
        repo_root: &Path,
        entry: &FileIndexEntry,
        cfg: &DriftConfig,
    ) -> Option<FileCallSiteExtraction> {
        let key = CallSiteCacheKey {
            repo_root: repo_root.to_path_buf(),
            path: entry.path.clone(),
            include_tests: cfg.include_tests,
        };
        if let Some(cached) = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            && cached.content_hash == entry.content_hash
        {
            return cached.extraction.clone();
        }
        let extracted = extract_file_call_sites(repo_root, entry, cfg);
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key,
                CachedCallSiteEntry {
                    content_hash: entry.content_hash,
                    extraction: extracted.clone(),
                },
            );
        extracted
    }

    fn prune_missing(&self, repo_root: &Path, index: &WorkspaceIndex) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|key, _| key.repo_root != repo_root || index.get_by_path(&key.path).is_some());
    }

    pub(super) fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[derive(Debug, Serialize)]
struct CallerHit {
    path: String,
    line: usize,
    snippet: String,
}

pub(super) fn run_tool_callers(
    repo_root: &Path,
    plan: &Plan,
    index: &WorkspaceIndex,
    call_cache: &DriftCallSiteCache,
    refreshed_files: usize,
    args: &Value,
    cfg: &McpConfig,
) -> Result<(String, Value)> {
    let target_path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_callers` requires `path`"))?;
    let raw_symbol = args
        .get("symbol")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`kiban_callers` requires `symbol`"))?;
    let max_tokens = usize_arg(args, "max_tokens")
        .filter(|&v| v > 0)
        .unwrap_or(cfg.default_page_tokens);
    let cursor = usize_arg(args, "cursor").unwrap_or(0);

    let (container_hint, member_name) = split_symbolic_member(raw_symbol);
    let definition = index.get_by_path(target_path).and_then(|entry| {
        entry
            .symbols
            .iter()
            .find(|sym| {
                sym.name == member_name
                    && container_hint.is_none_or(|hint| sym.container.as_deref() == Some(hint))
            })
            .or_else(|| entry.symbols.iter().find(|sym| sym.name == member_name))
            .map(|sym| {
                json!({
                    "path": entry.path,
                    "symbol": sym.name,
                    "container": sym.container,
                    "line": sym.line,
                    "is_exported": sym.is_public
                })
            })
    });

    let all_callers = collect_caller_hits(
        repo_root,
        index,
        target_path,
        member_name,
        definition
            .as_ref()
            .and_then(|d| d.get("line").and_then(Value::as_u64)),
    );

    // Token-based paging (4 chars ~= 1 token).
    let char_budget = max_tokens.saturating_mul(4);
    let mut page = Vec::new();
    let mut used_chars = 0usize;
    let mut next_cursor: Option<usize> = None;
    for (idx, hit) in all_callers.iter().enumerate().skip(cursor) {
        let cost = hit.path.len() + hit.snippet.len() + 24;
        if used_chars + cost > char_budget && !page.is_empty() {
            next_cursor = Some(idx);
            break;
        }
        used_chars += cost;
        page.push(hit);
    }

    let drift_cfg = ArchConfig::from_plan(plan).map_or_default(|c| c.drift);
    let outliers = if drift_cfg.enabled {
        collect_member_outliers(repo_root, index, call_cache, member_name, &drift_cfg)
    } else {
        Vec::new()
    };

    let text = format!(
        "callers for {target_path}::{raw_symbol}: {} total, {} on page, {} outlier(s){}\n",
        all_callers.len(),
        page.len(),
        outliers.len(),
        next_cursor.map_or_else(String::new, |c| format!(" (next_cursor={c})"))
    );
    let structured = json!({
        "refreshed_files": refreshed_files,
        "path": target_path,
        "symbol": raw_symbol,
        "resolved_member": member_name,
        "definition": definition,
        "total_callers": all_callers.len(),
        "callers": page,
        "outliers": outliers,
        "next_cursor": next_cursor
    });
    Ok((text, structured))
}

fn collect_member_outliers(
    repo_root: &Path,
    index: &WorkspaceIndex,
    call_cache: &DriftCallSiteCache,
    member_name: &str,
    drift_cfg: &DriftConfig,
) -> Vec<OutlierFinding> {
    call_cache.prune_missing(repo_root, index);
    let entries: Vec<&FileIndexEntry> = index.entries().collect();
    let mut fn_definers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut visited_files = BTreeSet::new();
    let mut extracted_files: BTreeMap<usize, FileCallSiteExtraction> = BTreeMap::new();
    let mut next_callees = BTreeSet::new();
    let target_set = BTreeSet::from([member_name.to_owned()]);

    for (idx, entry) in entries.iter().enumerate() {
        let mut defines_member = false;
        for sym in &entry.symbols {
            if sym.role == SymbolRole::Function {
                fn_definers.entry(sym.name.as_str()).or_default().push(idx);
                if sym.name == member_name {
                    defines_member = true;
                }
            }
        }
        let references_member = entry
            .references
            .binary_search_by(|r| r.as_str().cmp(member_name))
            .is_ok();
        if (references_member || defines_member)
            && visited_files.insert(idx)
            && let Some(extracted) = call_cache.get_or_extract(repo_root, entry, drift_cfg)
        {
            next_callees.extend(extracted.callees_of_callers(&target_set));
            next_callees.extend(extracted.callees_of_functions(&target_set));
            extracted_files.insert(idx, extracted);
        }
    }

    let mut expanded_callees = BTreeSet::from([member_name.to_owned()]);
    for _ in 0..drift_cfg.transitive_guard_hops {
        let pending: BTreeSet<String> = next_callees
            .difference(&expanded_callees)
            .cloned()
            .collect();
        if pending.is_empty() {
            break;
        }
        expanded_callees.extend(pending.iter().cloned());
        let def_files: BTreeSet<usize> = pending
            .iter()
            .filter_map(|callee| fn_definers.get(callee.as_str()))
            .flatten()
            .copied()
            .collect();
        let mut hop_callees = BTreeSet::new();
        for def_idx in def_files {
            if visited_files.insert(def_idx)
                && let Some(entry) = entries.get(def_idx)
                && let Some(extracted) = call_cache.get_or_extract(repo_root, entry, drift_cfg)
            {
                extracted_files.insert(def_idx, extracted);
            }
            if let Some(extracted) = extracted_files.get(&def_idx) {
                hop_callees.extend(extracted.callees_of_functions(&pending));
            }
        }
        next_callees = hop_callees;
    }

    let refs: Vec<&FileCallSiteExtraction> = extracted_files.values().collect();
    let bags: Vec<_> = finalize_extracted_call_bags(&refs, drift_cfg)
        .into_iter()
        .filter(|bag| bag.symbol == member_name)
        .collect();
    detect_call_site_outliers(&bags, drift_cfg)
}

fn collect_caller_hits(
    repo_root: &Path,
    index: &WorkspaceIndex,
    target_path: &str,
    member_name: &str,
    def_line: Option<u64>,
) -> Vec<CallerHit> {
    let mut hits = Vec::new();
    for entry in index.entries() {
        if entry
            .references
            .binary_search_by(|r| r.as_str().cmp(member_name))
            .is_err()
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        for (idx, line) in text.lines().enumerate() {
            if contains_ident(line, member_name) {
                let line_no = idx + 1;
                if entry.path == target_path && def_line == u64::try_from(line_no).ok() {
                    continue;
                }
                hits.push(CallerHit {
                    path: entry.path.clone(),
                    line: line_no,
                    snippet: line.trim().to_owned(),
                });
            }
        }
    }
    hits
}

fn split_symbolic_member(raw: &str) -> (Option<&str>, &str) {
    raw.rsplit_once('.')
        .or_else(|| raw.rsplit_once("::"))
        .map_or((None, raw), |(container, member)| (Some(container), member))
}

fn contains_ident(text: &str, ident: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| tok == ident)
}
