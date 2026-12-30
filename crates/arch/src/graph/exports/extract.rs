//! Language re-export parsers for [`super::CanonicalExportIndex`].

use std::collections::BTreeMap;

use kiban_syntax::lang::Language;

use crate::graph::{
    ModuleGraph,
    imports::{leading_quoted, parse_ts_tree, slice_node_text},
    resolve::join_posix_relative,
};

pub(super) type DirectEdgeMap<'a> = BTreeMap<usize, Vec<(&'a str, usize)>>;

#[derive(Debug, Clone)]
pub(super) enum ReexportLink {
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

pub(super) fn build_direct_edge_map(graph: &ModuleGraph) -> DirectEdgeMap<'_> {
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

pub(super) fn extract_reexports(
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
        let Some(target_path) = leading_quoted(rhs)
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
    let base = join_posix_relative(dir, specifier);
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
