//! Workspace export and re-export alias map.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_index::FileIndexEntry;
use kiban_syntax::lang::Language;
use serde::{Deserialize, Serialize};

use super::{
    ModuleGraph,
    imports::{parse_ts_tree, slice_node_text},
};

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

type DirectEdgeMap<'a> = BTreeMap<usize, Vec<(&'a str, usize)>>;

#[derive(Debug, Clone)]
enum ReexportLink {
    Wildcard {
        target_path: String,
    },
    Namespace {
        exported_name: String,
    },
    Named {
        target_path: String,
        imported_name: String,
        exported_name: String,
    },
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

fn build_direct_edge_map(graph: &ModuleGraph) -> DirectEdgeMap<'_> {
    let mut by_source: DirectEdgeMap<'_> = BTreeMap::new();
    for edge in &graph.edges {
        if !edge.is_indirect {
            by_source
                .entry(edge.from)
                .or_default()
                .push((edge.raw_specifier.as_str(), edge.to));
        }
    }
    by_source
}

fn extract_reexports(
    module_path: &str,
    lang: Language,
    source: &str,
    graph: &ModuleGraph,
    direct_edges: &DirectEdgeMap<'_>,
) -> Vec<ReexportLink> {
    match lang {
        Language::TypeScript | Language::Tsx => {
            extract_ts_reexports(module_path, source, graph, direct_edges)
        }
        Language::Rust => extract_rust_reexports(module_path, source, graph, direct_edges),
        Language::Python => extract_python_reexports(module_path, source, graph, direct_edges),
        Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml
        | Language::Luau
        | Language::Swift
        | Language::Go => Vec::new(),
    }
}

fn extract_python_reexports(
    module_path: &str,
    source: &str,
    graph: &ModuleGraph,
    direct_edges: &DirectEdgeMap<'_>,
) -> Vec<ReexportLink> {
    let Some(tree) = (module_path.ends_with("/__init__.py") || module_path == "__init__.py")
        .then(|| parse_ts_tree(source, Language::Python))
        .flatten()
    else {
        return Vec::new();
    };
    let bytes = source.as_bytes();
    let mut links = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if node.kind() == "import_from_statement"
            && let Some(raw_mod) = node
                .child_by_field_name("module_name")
                .and_then(|mod_node| slice_node_text(mod_node, bytes))
                .map(str::trim)
                .filter(|m| !m.is_empty())
        {
            let mut wc = node.walk();
            let is_wildcard = node
                .named_children(&mut wc)
                .any(|child| child.kind() == "wildcard_import");
            if is_wildcard {
                if let Some(target_path) =
                    resolve_reexport_target(module_path, raw_mod, graph, direct_edges)
                {
                    links.push(ReexportLink::Wildcard { target_path });
                }
            } else {
                let dots_only = raw_mod.chars().all(|ch| ch == '.');
                let mut nc = node.walk();
                for imported in node.children_by_field_name("name", &mut nc) {
                    let (orig_node, alias_node) = if imported.kind() == "aliased_import" {
                        (
                            imported.child_by_field_name("name").unwrap_or(imported),
                            imported.child_by_field_name("alias"),
                        )
                    } else {
                        (imported, None)
                    };
                    let Some(imported_name) = slice_node_text(orig_node, bytes)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let exported_name = alias_node
                        .and_then(|a| slice_node_text(a, bytes))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(imported_name);
                    let item_spec = if dots_only {
                        format!("{raw_mod}{imported_name}")
                    } else {
                        format!("{raw_mod}.{imported_name}")
                    };
                    let target_path =
                        resolve_reexport_target(module_path, &item_spec, graph, direct_edges)
                            .or_else(|| {
                                resolve_reexport_target(module_path, raw_mod, graph, direct_edges)
                            });
                    if let Some(target_path) = target_path {
                        links.push(ReexportLink::Named {
                            target_path,
                            imported_name: imported_name.to_owned(),
                            exported_name: exported_name.to_owned(),
                        });
                    }
                }
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return links;
            }
        }
    }
}

fn extract_ts_reexports(
    module_path: &str,
    source: &str,
    graph: &ModuleGraph,
    direct_edges: &DirectEdgeMap<'_>,
) -> Vec<ReexportLink> {
    let mut links = Vec::new();
    for raw_line in source.lines() {
        let line = raw_line.trim();
        let Some((lhs, rhs)) = line
            .starts_with("export ")
            .then(|| line.split_once(" from "))
            .flatten()
        else {
            continue;
        };
        let Some(target_path) = first_quoted(rhs)
            .and_then(|spec| resolve_reexport_target(module_path, &spec, graph, direct_edges))
        else {
            continue;
        };
        let lhs_trim = lhs.trim();
        let after_export = lhs_trim.strip_prefix("export ").unwrap_or("").trim();
        let after_type = after_export
            .strip_prefix("type ")
            .map_or(after_export, str::trim);
        if let Some(after_star) = after_type.strip_prefix('*') {
            let tail = after_star.trim();
            if tail.is_empty() {
                links.push(ReexportLink::Wildcard { target_path });
            } else if let Some(alias) = tail
                .strip_prefix("as")
                .filter(|rest| rest.starts_with(char::is_whitespace))
                .map(str::trim)
                .filter(|name| is_valid_ts_ident(name))
            {
                links.push(ReexportLink::Namespace {
                    exported_name: alias.to_owned(),
                });
            }
        } else if let Some(open) = lhs_trim.find('{')
            && let Some(close) = lhs_trim.rfind('}')
            && close > open
        {
            push_named_reexports(
                lhs_trim.get(open + 1..close).unwrap_or(""),
                &target_path,
                &mut links,
            );
        }
    }
    links
}

fn is_valid_ts_ident(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
}

fn extract_rust_reexports(
    module_path: &str,
    source: &str,
    graph: &ModuleGraph,
    direct_edges: &DirectEdgeMap<'_>,
) -> Vec<ReexportLink> {
    let mut links = Vec::new();
    for raw_line in source.lines() {
        let line = raw_line.trim();
        let Some((prefix, tail)) = line
            .strip_prefix("pub use ")
            .and_then(|rest| rest.trim_end_matches(';').trim().rsplit_once("::"))
        else {
            continue;
        };
        let Some(target_path) = resolve_reexport_target(module_path, prefix, graph, direct_edges)
        else {
            continue;
        };
        if tail == "*" {
            links.push(ReexportLink::Wildcard { target_path });
        } else if let Some(inner) = tail.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            push_named_reexports(inner, &target_path, &mut links);
        } else {
            push_named_reexports(tail, &target_path, &mut links);
        }
    }
    links
}

fn push_named_reexports(raw_list: &str, target_path: &str, links: &mut Vec<ReexportLink>) {
    for part in raw_list.split(',') {
        let cleaned = part.trim().trim_start_matches("type ").trim();
        if cleaned.is_empty() {
            continue;
        }
        let (imported, exported) = match cleaned.split_once(" as ") {
            Some((orig, alias)) => (orig.trim(), alias.trim()),
            None => (cleaned, cleaned),
        };
        if !imported.is_empty() && !exported.is_empty() {
            links.push(ReexportLink::Named {
                target_path: target_path.to_owned(),
                imported_name: imported.to_owned(),
                exported_name: exported.to_owned(),
            });
        }
    }
}

fn resolve_reexport_target(
    module_path: &str,
    specifier: &str,
    graph: &ModuleGraph,
    direct_edges: &DirectEdgeMap<'_>,
) -> Option<String> {
    if let Some(src_id) = graph.id_for_path(module_path)
        && let Some(edges) = direct_edges.get(&src_id)
    {
        let scoped_prefix = format!("{specifier}::");
        let py_prefix = (!specifier.ends_with('.')).then(|| format!("{specifier}."));
        let matched = edges
            .iter()
            .find(|&&(raw_specifier, _)| raw_specifier == specifier)
            .or_else(|| {
                edges.iter().find(|&&(raw_specifier, _)| {
                    raw_specifier.starts_with(&scoped_prefix)
                        || py_prefix
                            .as_deref()
                            .is_some_and(|prefix| raw_specifier.starts_with(prefix))
                })
            });
        if let Some(path) = matched
            .and_then(|&(_, target_id)| graph.nodes.get(target_id))
            .map(|dst| dst.path.clone())
        {
            return Some(path);
        }
    }
    let dir = module_path.rsplit_once('/').map_or("", |(d, _)| d);
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in specifier.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                let _ = parts.pop();
            }
            other => parts.push(other),
        }
    }
    let base = parts.join("/");
    [
        base.clone(),
        format!("{base}.ts"),
        format!("{base}.tsx"),
        format!("{base}/index.ts"),
        format!("{base}/index.tsx"),
        format!("{base}.rs"),
        format!("{base}/mod.rs"),
    ]
    .into_iter()
    .find(|candidate| graph.id_for_path(candidate).is_some())
}

fn first_quoted(text: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(start) = text.find(quote) {
            let rest = text.get(start + 1..)?;
            if let Some(end) = rest.find(quote) {
                return rest.get(..end).map(str::to_owned);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
