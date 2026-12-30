//! Workspace export and re-export alias map.

mod extract;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_index::FileIndexEntry;
use serde::{Deserialize, Serialize};

use self::extract::{ReexportLink, build_direct_edge_map, extract_reexports};
use super::ModuleGraph;

/// One module that exports a symbol directly or via re-export.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExportCandidate {
    /// Repo-relative path of the exporting file.
    pub module_path: String,
    /// Name exposed by `module_path`.
    pub exported_name: String,
    /// Repo-relative path of the source file that defines the symbol.
    pub canonical_declaring_path: String,
    /// Original name in the source file.
    pub canonical_name: String,
    /// True if `module_path` re-exports from another file.
    pub is_barrel: bool,
}

impl ExportCandidate {
    fn direct(path: &str, name: &str) -> Self {
        Self {
            module_path: path.to_owned(),
            exported_name: name.to_owned(),
            canonical_declaring_path: path.to_owned(),
            canonical_name: name.to_owned(),
            is_barrel: false,
        }
    }
}

/// Direct exports and re-export aliases that point to one source symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalSymbolGroup {
    /// Repo-relative path of the source file.
    pub canonical_declaring_path: String,
    /// Source symbol name.
    pub canonical_name: String,
    /// Direct and barrel paths for this symbol.
    pub candidates: Vec<ExportCandidate>,
}

/// Map of workspace exports and aliases grouped by source symbol.
#[derive(Debug, Clone, Default)]
pub struct CanonicalExportIndex {
    groups: Vec<CanonicalSymbolGroup>,
    by_exported_name: BTreeMap<String, Vec<ExportCandidate>>,
}

impl CanonicalExportIndex {
    /// Builds a [`CanonicalExportIndex`] by reading files under `repo_root`.
    #[must_use]
    pub fn build(repo_root: &Path, entries: &[FileIndexEntry], graph: &ModuleGraph) -> Self {
        let mut sources = BTreeMap::new();
        for entry in entries {
            if let Ok(text) = fs::read_to_string(repo_root.join(&entry.path)) {
                sources.insert(entry.path.clone(), text);
            }
        }
        Self::build_from_sources(&sources, entries, graph)
    }

    /// Builds a [`CanonicalExportIndex`] from in-memory `sources`.
    #[must_use]
    pub fn build_from_sources(
        sources: &BTreeMap<String, String>,
        entries: &[FileIndexEntry],
        graph: &ModuleGraph,
    ) -> Self {
        let mut resolved: BTreeMap<String, BTreeSet<ExportCandidate>> = BTreeMap::new();
        let mut reexports: BTreeMap<String, Vec<ReexportLink>> = BTreeMap::new();
        let direct_edges = build_direct_edge_map(graph);

        for entry in entries {
            let bucket = resolved.entry(entry.path.clone()).or_default();
            for sym in &entry.symbols {
                if sym.is_public {
                    bucket.insert(ExportCandidate::direct(&entry.path, &sym.name));
                }
            }
            if let Some(builtin) = entry.lang.as_builtin()
                && let Some(src) = sources.get(&entry.path)
            {
                let links = extract_reexports(&entry.path, builtin, src, graph, &direct_edges);
                if !links.is_empty() {
                    reexports.insert(entry.path.clone(), links);
                }
            }
        }

        propagate_reexports(&reexports, entries.len().saturating_add(2), &mut resolved);
        assemble_index(resolved)
    }

    /// Returns all symbol groups, with direct files and barrel aliases.
    #[must_use]
    pub fn canonical_groups(&self) -> &[CanonicalSymbolGroup] {
        &self.groups
    }

    /// Returns all export paths that expose `symbol_name`.
    #[must_use]
    pub fn candidates_for_symbol(&self, symbol_name: &str) -> &[ExportCandidate] {
        self.by_exported_name
            .get(symbol_name)
            .map_or(&[], Vec::as_slice)
    }

    /// Finds the group for a symbol exported by `module_path`.
    #[must_use]
    pub fn canonical_group_for(
        &self,
        module_path: &str,
        exported_name: &str,
    ) -> Option<&CanonicalSymbolGroup> {
        self.groups.iter().find(|group| {
            group
                .candidates
                .iter()
                .any(|c| c.module_path == module_path && c.exported_name == exported_name)
        })
    }
}

fn propagate_reexports(
    reexports: &BTreeMap<String, Vec<ReexportLink>>,
    max_iters: usize,
    resolved: &mut BTreeMap<String, BTreeSet<ExportCandidate>>,
) {
    for _ in 0..max_iters {
        let mut changed = false;
        for (module_path, links) in reexports {
            let additions = collect_reexport_additions(module_path, links, resolved);
            let bucket = resolved.entry(module_path.clone()).or_default();
            for cand in additions {
                if bucket.insert(cand) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

fn collect_reexport_additions(
    module_path: &str,
    links: &[ReexportLink],
    resolved: &BTreeMap<String, BTreeSet<ExportCandidate>>,
) -> Vec<ExportCandidate> {
    let mut additions = Vec::new();
    for link in links {
        match link {
            ReexportLink::Wildcard { target_path } => {
                if let Some(target_cands) = resolved.get(target_path) {
                    for cand in target_cands {
                        additions.push(ExportCandidate {
                            module_path: module_path.to_owned(),
                            is_barrel: module_path != cand.canonical_declaring_path,
                            ..cand.clone()
                        });
                    }
                }
            }
            ReexportLink::Namespace { exported_name } => {
                additions.push(ExportCandidate {
                    module_path: module_path.to_owned(),
                    exported_name: exported_name.clone(),
                    canonical_declaring_path: module_path.to_owned(),
                    canonical_name: exported_name.clone(),
                    is_barrel: false,
                });
            }
            ReexportLink::Named {
                target_path,
                imported_name,
                exported_name,
            } => {
                if let Some(target_cands) = resolved.get(target_path) {
                    for cand in target_cands {
                        if cand.exported_name == *imported_name {
                            additions.push(ExportCandidate {
                                module_path: module_path.to_owned(),
                                exported_name: exported_name.clone(),
                                is_barrel: module_path != cand.canonical_declaring_path,
                                ..cand.clone()
                            });
                        }
                    }
                }
            }
        }
    }
    additions
}

fn assemble_index(resolved: BTreeMap<String, BTreeSet<ExportCandidate>>) -> CanonicalExportIndex {
    let mut by_canonical: BTreeMap<(String, String), Vec<ExportCandidate>> = BTreeMap::new();
    let mut by_exported_name: BTreeMap<String, Vec<ExportCandidate>> = BTreeMap::new();
    for cands in resolved.into_values() {
        for cand in cands {
            by_exported_name
                .entry(cand.exported_name.clone())
                .or_default()
                .push(cand.clone());
            by_canonical
                .entry((
                    cand.canonical_declaring_path.clone(),
                    cand.canonical_name.clone(),
                ))
                .or_default()
                .push(cand);
        }
    }

    let groups = by_canonical
        .into_iter()
        .map(|((decl_path, decl_name), mut candidates)| {
            candidates.sort();
            candidates.dedup();
            CanonicalSymbolGroup {
                canonical_declaring_path: decl_path,
                canonical_name: decl_name,
                candidates,
            }
        })
        .collect();

    for list in by_exported_name.values_mut() {
        list.sort();
        list.dedup();
    }

    CanonicalExportIndex {
        groups,
        by_exported_name,
    }
}
