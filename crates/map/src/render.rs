//! Token-capped repo skeleton, file-context, module-API, and Shared Utility
//! Hotspots views for `kiban map`.

#[cfg(test)]
mod tests;

use std::fmt::Write as _;

use kiban_index::{FileIndexEntry, SymbolRole, WorkspaceIndex};
use serde::Serialize;

use crate::collisions::{SymbolClash, find_all_clashes};
use crate::config::{CollisionConfig, MapConfig, TokenCounterMode};
use crate::graph::{RankedFile, ReferenceGraph, file_module_key, is_test_path};

/// Selected `kiban map` view mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MapView {
    /// Ranked repo skeleton capped to `--tokens`.
    Skeleton,
    /// Cross-file declarations referenced by one target file.
    FileContext {
        /// Target file path.
        path: String,
    },
    /// Exported API surface for one module or directory prefix.
    ModuleApi {
        /// Module or directory prefix.
        module: String,
    },
}

/// Query parameters for building a [`MapReport`].
#[derive(Debug, Clone, Default)]
pub struct MapQuery {
    /// Optional token budget overriding `MapConfig::default_tokens`.
    pub tokens: Option<usize>,
    /// Optional focused file paths boosted in Personalized `PageRank`.
    pub focus: Vec<String>,
    /// Optional mentioned symbol names boosted in edge weighting.
    pub mentioned: Vec<String>,
    /// Optional `--file-context <path>` view.
    pub file_context: Option<String>,
    /// Optional `--module-api <module>` view.
    pub module_api: Option<String>,
    /// Include Shared Utility Hotspots section.
    pub include_hotspots: bool,
}

/// One symbol line rendered inside a [`FileSkeleton`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkeletonSymbol {
    /// Declared symbol name.
    pub name: String,
    /// 1-based line number.
    pub line: usize,
    /// Normalized signature text.
    pub signature: String,
    /// True when the symbol is public or exported.
    pub is_public: bool,
    /// Distinct calling files referencing this symbol.
    pub fan_in: usize,
}

/// One file block inside a [`MapReport`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileSkeleton {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Personalized `PageRank` score.
    pub score: f64,
    /// Rendered symbol signatures.
    pub symbols: Vec<SkeletonSymbol>,
}

/// One high-fan-in shared utility entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HotspotEntry {
    /// Repository-relative defining path.
    pub path: String,
    /// Module or crate key.
    pub module: String,
    /// 1-based line number.
    pub line: usize,
    /// Declared symbol name.
    pub name: String,
    /// Normalized signature.
    pub signature: String,
    /// Distinct calling files.
    pub callers: usize,
}

/// Structured output returned by `kiban map`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MapReport {
    /// Active view mode.
    pub view: MapView,
    /// Configured token cap for this render.
    pub token_budget: usize,
    /// Estimated token count of the rendered text output.
    pub estimated_tokens: usize,
    /// Total indexed files in the workspace.
    pub total_files: usize,
    /// Selected file skeletons in rank order.
    pub files: Vec<FileSkeleton>,
    /// High-fan-in shared helpers.
    pub hotspots: Vec<HotspotEntry>,
    /// Cross-module symbol clashes surfaced beside hotspots.
    pub clashes: Vec<SymbolClash>,
}

/// Estimates token count using the configured [`TokenCounterMode`].
#[must_use]
pub fn count_tokens(text: &str, mode: TokenCounterMode) -> usize {
    match mode {
        TokenCounterMode::CharsDiv4 => text.chars().count().div_ceil(4),
        TokenCounterMode::WordSymbol => {
            let mut count = 0usize;
            let mut in_word = false;
            for ch in text.chars() {
                if ch.is_whitespace() {
                    in_word = false;
                } else if ch.is_alphanumeric() || ch == '_' {
                    if !in_word {
                        count += 1;
                        in_word = true;
                    }
                } else {
                    count += 1;
                    in_word = false;
                }
            }
            count
        }
    }
}

/// Builds a [`MapReport`] from `index` and `query`.
#[must_use]
pub fn build_map_report(
    index: &WorkspaceIndex,
    map_cfg: &MapConfig,
    collision_cfg: &CollisionConfig,
    query: &MapQuery,
) -> MapReport {
    let token_budget = query.tokens.unwrap_or(map_cfg.default_tokens).max(1);
    let graph = ReferenceGraph::build(index, map_cfg, &query.mentioned);
    let ranked = graph.rank_files(map_cfg, &query.focus);

    let (view, all_candidates) = match (&query.file_context, &query.module_api) {
        (Some(target_path), _) => (
            MapView::FileContext {
                path: target_path.clone(),
            },
            build_file_context_candidates(index, &graph, &ranked, target_path),
        ),
        (None, Some(module)) => (
            MapView::ModuleApi {
                module: module.clone(),
            },
            build_module_api_candidates(index, &graph, &ranked, module),
        ),
        (None, None) => (
            MapView::Skeleton,
            build_skeleton_candidates(index, &graph, &ranked),
        ),
    };

    let (hotspots, clashes) = if query.include_hotspots && map_cfg.hotspots_limit > 0 {
        (
            collect_hotspots(&graph, map_cfg),
            find_all_clashes(index, collision_cfg, map_cfg.hotspots_limit),
        )
    } else {
        (Vec::new(), Vec::new())
    };

    // Binary search the longest prefix of ranked (file, symbol) lines that fits
    // within `token_budget`.
    let flat_items = flatten_candidates(&all_candidates);
    let mut lo = 0usize;
    let mut hi = flat_items.len();
    let mut best_files: Vec<FileSkeleton> = Vec::new();
    let mut best_tokens = 0usize;

    let mut active_hotspots = hotspots;
    let mut active_clashes = clashes;

    // If hotspots alone exceed half the budget in tiny token caps, trim them
    // first.
    let base_overhead = count_tokens(
        &render_sections(&view, &[], &active_hotspots, &active_clashes),
        map_cfg.token_mode,
    );
    if base_overhead > token_budget {
        active_hotspots.clear();
        active_clashes.clear();
    }

    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let candidate_files = rebuild_prefix(&all_candidates, mid);
        let rendered = render_sections(&view, &candidate_files, &active_hotspots, &active_clashes);
        let tokens = count_tokens(&rendered, map_cfg.token_mode);
        if tokens <= token_budget {
            best_files = candidate_files;
            best_tokens = tokens;
            if mid == flat_items.len() {
                break;
            }
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }

    MapReport {
        view,
        token_budget,
        estimated_tokens: best_tokens,
        total_files: index.len(),
        files: best_files,
        hotspots: active_hotspots,
        clashes: active_clashes,
    }
}

/// Renders a [`MapReport`] as compact plain text suitable for terminal or
/// agent prompts.
#[must_use]
pub fn render_map_text(report: &MapReport) -> String {
    render_sections(
        &report.view,
        &report.files,
        &report.hotspots,
        &report.clashes,
    )
}

fn render_sections(
    view: &MapView,
    files: &[FileSkeleton],
    hotspots: &[HotspotEntry],
    clashes: &[SymbolClash],
) -> String {
    let mut out = String::new();
    match view {
        MapView::Skeleton => {
            let _ = writeln!(out, "# Workspace Map");
        }
        MapView::FileContext { path } => {
            let _ = writeln!(out, "# File Context: {path}");
        }
        MapView::ModuleApi { module } => {
            let _ = writeln!(out, "# Module API: {module}");
        }
    }

    for file in files {
        out.push('\n');
        let _ = writeln!(out, "{}", file.path);
        for sym in &file.symbols {
            let sig = if sym.signature.is_empty() {
                sym.name.as_str()
            } else {
                sym.signature.as_str()
            };
            let _ = writeln!(out, "  L{}: {sig}", sym.line);
        }
    }

    if !hotspots.is_empty() {
        out.push('\n');
        let _ = writeln!(out, "## Shared Utility Hotspots");
        for entry in hotspots {
            let _ = writeln!(
                out,
                "  {} ({} callers, {} L{}): {}",
                entry.name, entry.callers, entry.path, entry.line, entry.signature
            );
        }
    }

    if !clashes.is_empty() {
        out.push('\n');
        let _ = writeln!(out, "## Cross-Module Symbol Clashes");
        for clash in clashes {
            let _ = writeln!(
                out,
                "  {} ({}:L{}) <-> {} ({}:L{}) [score {:.2}]",
                clash.left_name,
                clash.left_path,
                clash.left_line,
                clash.right_name,
                clash.right_path,
                clash.right_line,
                clash.score
            );
        }
    }

    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisibilityFilter {
    All,
    PublicOnly,
}

fn build_skeleton_candidates(
    index: &WorkspaceIndex,
    graph: &ReferenceGraph<'_>,
    ranked: &[RankedFile],
) -> Vec<FileSkeleton> {
    let mut out = Vec::new();
    for rf in ranked {
        let Some(entry) = index.get_by_path(&rf.path) else {
            continue;
        };
        let symbols = collect_file_symbols(entry, graph, VisibilityFilter::All, None);
        if !symbols.is_empty() {
            out.push(FileSkeleton {
                path: rf.path.clone(),
                score: rf.score,
                symbols,
            });
        }
    }
    out
}

fn build_file_context_candidates(
    index: &WorkspaceIndex,
    graph: &ReferenceGraph<'_>,
    ranked: &[RankedFile],
    target_path: &str,
) -> Vec<FileSkeleton> {
    let Some(target) = find_entry_by_path_or_suffix(index, target_path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rf in ranked {
        if rf.path == target.path {
            continue;
        }
        let Some(entry) = index.get_by_path(&rf.path) else {
            continue;
        };
        let symbols = collect_file_symbols(
            entry,
            graph,
            VisibilityFilter::All,
            Some(&target.references),
        );
        if !symbols.is_empty() {
            out.push(FileSkeleton {
                path: rf.path.clone(),
                score: rf.score,
                symbols,
            });
        }
    }
    out
}

fn build_module_api_candidates(
    index: &WorkspaceIndex,
    graph: &ReferenceGraph<'_>,
    ranked: &[RankedFile],
    module: &str,
) -> Vec<FileSkeleton> {
    let norm = module.trim_matches('/');
    let mut out = Vec::new();
    for rf in ranked {
        let matches_module = rf.path == norm
            || rf.path.starts_with(&format!("{norm}/"))
            || file_module_key(&rf.path) == norm;
        if !matches_module {
            continue;
        }
        let Some(entry) = index.get_by_path(&rf.path) else {
            continue;
        };
        let symbols = collect_file_symbols(entry, graph, VisibilityFilter::PublicOnly, None);
        if !symbols.is_empty() {
            out.push(FileSkeleton {
                path: rf.path.clone(),
                score: rf.score,
                symbols,
            });
        }
    }
    out
}

fn collect_file_symbols(
    entry: &FileIndexEntry,
    graph: &ReferenceGraph<'_>,
    visibility: VisibilityFilter,
    referenced_filter: Option<&[String]>,
) -> Vec<SkeletonSymbol> {
    let mut syms = Vec::new();
    for sym in &entry.symbols {
        if sym.role == SymbolRole::Impl {
            continue;
        }
        if visibility == VisibilityFilter::PublicOnly && !sym.is_public {
            continue;
        }
        if let Some(refs) = referenced_filter
            && refs.binary_search(&sym.name).is_err()
        {
            continue;
        }
        let fan_in = graph.caller_count_for(&entry.path, &sym.name);
        syms.push(SkeletonSymbol {
            name: sym.name.clone(),
            line: sym.line,
            signature: sym.signature.clone(),
            is_public: sym.is_public,
            fan_in,
        });
    }
    syms
}

fn collect_hotspots(graph: &ReferenceGraph<'_>, map_cfg: &MapConfig) -> Vec<HotspotEntry> {
    let mut hotspots = Vec::new();
    for (file_idx, entry) in graph.files.iter().enumerate() {
        if is_test_path(&entry.path) {
            continue;
        }
        let module = file_module_key(&entry.path);
        for sym in &entry.symbols {
            if !matches!(sym.role, SymbolRole::Function | SymbolRole::TypeDecl) {
                continue;
            }
            let callers = graph
                .symbol_callers
                .get(&(file_idx, sym.name.clone()))
                .map_or(0, Vec::len);
            if callers >= map_cfg.hotspots_min_callers {
                hotspots.push(HotspotEntry {
                    path: entry.path.clone(),
                    module: module.clone(),
                    line: sym.line,
                    name: sym.name.clone(),
                    signature: sym.signature.clone(),
                    callers,
                });
            }
        }
    }
    hotspots.sort_by(|a, b| {
        b.callers
            .cmp(&a.callers)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
    hotspots.truncate(map_cfg.hotspots_limit);
    hotspots
}

fn find_entry_by_path_or_suffix<'a>(
    index: &'a WorkspaceIndex,
    target: &str,
) -> Option<&'a FileIndexEntry> {
    let norm = target.trim_start_matches("./");
    if let Some(exact) = index.get_by_path(norm) {
        return Some(exact);
    }
    index.entries().find(|entry| entry.path.ends_with(norm))
}

fn flatten_candidates(candidates: &[FileSkeleton]) -> Vec<(usize, usize)> {
    let mut items = Vec::new();
    for (fi, file) in candidates.iter().enumerate() {
        for si in 0..file.symbols.len() {
            items.push((fi, si));
        }
    }
    items
}

fn rebuild_prefix(candidates: &[FileSkeleton], limit: usize) -> Vec<FileSkeleton> {
    let mut remaining = limit;
    let mut out = Vec::new();
    for file in candidates {
        if remaining == 0 {
            break;
        }
        let take = file.symbols.len().min(remaining);
        if take > 0 {
            out.push(FileSkeleton {
                path: file.path.clone(),
                score: file.score,
                symbols: file.symbols.get(..take).unwrap_or(&[]).to_vec(),
            });
            remaining -= take;
        }
    }
    out
}
