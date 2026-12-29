//! Builds the symbol graph, roots, and dead-code penalties.

use std::collections::{BTreeMap, BTreeSet};

use globset::GlobSet;
use kiban_index::{
    ArtifactOverlay, FileIndexEntry, IndexedSymbol, SymbolRole, extract_short_symbol_name,
};
use kiban_syntax::{
    Node, Parser, Tree,
    lang::{Language, LanguageId},
    path::is_test_path,
    rust_scope::{has_test_attribute, is_in_rust_test_code},
};

use super::scoring::PenaltySignal;
use crate::graph::ModuleGraph;

pub(super) struct SymbolNode<'a> {
    pub(super) path: &'a str,
    pub(super) symbol: &'a IndexedSymbol,
    pub(super) is_test_symbol: bool,
    pub(super) penalties: Vec<PenaltySignal>,
}

pub(super) struct SymbolGraph<'a> {
    pub(super) nodes: Vec<SymbolNode<'a>>,
    pub(super) adj: Vec<Vec<usize>>,
    pub(super) roots_everything: Vec<usize>,
    pub(super) roots_production: Vec<usize>,
    pub(super) root_module_paths: BTreeSet<String>,
}

impl<'a> SymbolGraph<'a> {
    pub(super) fn build(
        file_sources: &BTreeMap<String, String>,
        entries: &'a [FileIndexEntry],
        mod_graph: &ModuleGraph,
        custom_roots: Option<&GlobSet>,
        overlay: Option<&ArtifactOverlay>,
    ) -> Self {
        let mut nodes = Vec::new();
        let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut by_path: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut roots_everything = Vec::new();
        let mut roots_production = Vec::new();
        let mut root_module_paths = BTreeSet::new();

        let evidence_flags = WorkspaceEvidenceFlags {
            has_parse_errors: !mod_graph.evidence.parse_errors.is_empty(),
            has_dynamic_imports: !mod_graph.evidence.unresolved_dynamic_imports.is_empty(),
        };

        for entry in entries {
            let is_test = is_test_path(&entry.path);
            let source = file_sources.get(&entry.path).map_or("", String::as_str);
            let is_entry_file = is_entry_point_path(&entry.path)
                || is_script_entry_source(&entry.lang, source)
                || custom_roots.is_some_and(|g| g.is_match(&entry.path));
            if is_entry_file || is_test {
                root_module_paths.insert(entry.path.clone());
            }
            let rust_test_ranges = if is_test {
                Vec::new()
            } else {
                rust_inline_test_ranges(&entry.path, &entry.lang, source)
            };
            let go_package = go_package_name(&entry.lang, source);
            let impl_type_ranges = implementing_type_ranges(&entry.lang, source);

            for sym in &entry.symbols {
                if matches!(sym.role, SymbolRole::Impl | SymbolRole::Module) {
                    continue;
                }
                let id = nodes.len();
                let penalties =
                    detect_symbol_penalties(sym, source, evidence_flags, &impl_type_ranges);
                let is_custom_root =
                    custom_roots.is_some_and(|g| g.is_match(&entry.path) || g.is_match(&sym.name));
                let is_test_symbol =
                    is_test || in_byte_ranges(&rust_test_ranges, sym.byte_start, sym.byte_end);
                let is_prod_root = !is_test_symbol
                    && (sym.name == "main"
                        || is_entry_file
                        || is_custom_root
                        || (sym.is_public && is_crate_export_path(&entry.path))
                        || is_go_library_export(
                            &entry.path,
                            &entry.lang,
                            go_package.as_deref(),
                            sym,
                        ));

                if is_prod_root {
                    roots_production.push(id);
                    roots_everything.push(id);
                    root_module_paths.insert(entry.path.clone());
                } else if is_test_symbol {
                    roots_everything.push(id);
                }

                by_name.entry(sym.name.clone()).or_default().push(id);
                by_path.entry(entry.path.clone()).or_default().push(id);
                nodes.push(SymbolNode {
                    path: &entry.path,
                    symbol: sym,
                    is_test_symbol,
                    penalties,
                });
            }
        }

        let mut adj = build_symbol_adj(entries, file_sources, &nodes, &by_name, &by_path);
        if let Some(ov) = overlay {
            apply_overlay_reference_edges(ov, &nodes, &by_path, &mut adj);
        }

        Self {
            nodes,
            adj,
            roots_everything,
            roots_production,
            root_module_paths,
        }
    }
}

pub(super) fn is_entry_point_path(path: &str) -> bool {
    path == "kiban.luau"
        || path == ".kiban/init.luau"
        || path.ends_with("/kiban.luau")
        || path.ends_with("/.kiban/init.luau")
        || path.ends_with("/main.rs")
        || path == "src/main.rs"
        || path.ends_with("/lib.rs")
        || path == "src/lib.rs"
        || path.ends_with("/build.rs")
        || path == "build.rs"
        || path.ends_with("/index.ts")
        || path.ends_with("/main.go")
        || path == "__main__.py"
        || path.ends_with("/__main__.py")
        || path == "manage.py"
        || path.ends_with("/manage.py")
        || path == "wsgi.py"
        || path.ends_with("/wsgi.py")
        || path == "asgi.py"
        || path.ends_with("/asgi.py")
        || path == "setup.py"
        || path.ends_with("/setup.py")
}

fn is_script_entry_source(lang: &LanguageId, source: &str) -> bool {
    (source.starts_with("#!")
        && !source.starts_with("#![")
        && lang.as_builtin() != Some(Language::Rust))
        || (lang.as_builtin() == Some(Language::Python) && has_python_main_guard(source))
}

fn has_python_main_guard(source: &str) -> bool {
    source.lines().any(|line| {
        (line.starts_with("if ") || line.starts_with("if("))
            && line.contains("__name__")
            && (line.contains(r#""__main__""#) || line.contains("'__main__'"))
    })
}

fn apply_overlay_reference_edges(
    overlay: &ArtifactOverlay,
    nodes: &[SymbolNode<'_>],
    by_path: &BTreeMap<String, Vec<usize>>,
    adj: &mut [Vec<usize>],
) {
    let unique_refs: BTreeSet<(&str, &str)> = overlay
        .reference_edges
        .iter()
        .map(|(ref_file, symbol_id)| (ref_file.as_str(), symbol_id.as_str()))
        .collect();
    let mut touched_callers = BTreeSet::new();

    for (ref_file, symbol_id) in unique_refs {
        let Some(callers) = by_path.get(ref_file) else {
            continue;
        };
        let short_name = extract_short_symbol_name(symbol_id);
        let defining_files = overlay.files_for_symbol(symbol_id);
        if short_name.is_empty() || defining_files.is_empty() {
            continue;
        }
        let mut targets = Vec::new();
        for def_file in defining_files {
            if def_file == ref_file {
                continue;
            }
            if let Some(def_nodes) = by_path.get(def_file) {
                for &target_id in def_nodes {
                    if nodes
                        .get(target_id)
                        .is_some_and(|node| node.symbol.name == short_name)
                    {
                        targets.push(target_id);
                    }
                }
            }
        }
        if targets.is_empty() {
            continue;
        }
        targets.sort_unstable();
        targets.dedup();
        for &caller_id in callers {
            if let Some(edges) = adj.get_mut(caller_id) {
                edges.extend(targets.iter().copied().filter(|&tid| tid != caller_id));
                touched_callers.insert(caller_id);
            }
        }
    }

    for caller_id in touched_callers {
        if let Some(edges) = adj.get_mut(caller_id) {
            edges.sort_unstable();
            edges.dedup();
        }
    }
}

fn build_symbol_adj(
    entries: &[FileIndexEntry],
    file_sources: &BTreeMap<String, String>,
    nodes: &[SymbolNode<'_>],
    by_name: &BTreeMap<String, Vec<usize>>,
    by_path: &BTreeMap<String, Vec<usize>>,
) -> Vec<Vec<usize>> {
    let mut adj = vec![Vec::new(); nodes.len()];
    for entry in entries {
        let source = file_sources.get(&entry.path).map_or("", String::as_str);
        let callers = by_path.get(&entry.path).cloned().unwrap_or_default();
        let caller_tokens: Vec<(usize, BTreeSet<&str>)> = callers
            .iter()
            .filter_map(|&caller_id| {
                let caller_node = nodes.get(caller_id)?;
                let body = source
                    .get(caller_node.symbol.byte_start..caller_node.symbol.byte_end)
                    .unwrap_or(source);
                let idents = body
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .filter(|tok| !tok.is_empty())
                    .collect();
                Some((caller_id, idents))
            })
            .collect();
        for ref_name in &entry.references {
            let Some(targets) = by_name.get(ref_name) else {
                continue;
            };
            for (caller_id, idents) in &caller_tokens {
                if !idents.contains(ref_name.as_str()) {
                    continue;
                }
                for &target_id in targets {
                    if target_id != *caller_id
                        && let Some(edges) = adj.get_mut(*caller_id)
                    {
                        edges.push(target_id);
                    }
                }
            }
        }
    }
    adj
}

#[derive(Clone, Copy)]
struct WorkspaceEvidenceFlags {
    has_parse_errors: bool,
    has_dynamic_imports: bool,
}

fn detect_symbol_penalties(
    sym: &IndexedSymbol,
    source: &str,
    flags: WorkspaceEvidenceFlags,
    impl_type_ranges: &[(usize, usize)],
) -> Vec<PenaltySignal> {
    let mut signals = Vec::new();
    let snippet = source.get(sym.byte_start..sym.byte_end).unwrap_or("");
    let decl_line = snippet.lines().next().unwrap_or("");
    let header_window = attached_header_above(source, sym.line, 4);

    if sym.is_public {
        signals.push(PenaltySignal::PublicExport);
    }
    if sym
        .container
        .as_deref()
        .is_some_and(|c| c.contains(" for "))
        || in_byte_ranges(impl_type_ranges, sym.byte_start, sym.byte_end)
        || header_window.contains("@override")
    {
        signals.push(PenaltySignal::TraitMethod);
    }
    if header_window.contains("#[no_mangle]")
        || header_window.contains(r#"extern "C""#)
        || decl_line.contains(r#"extern "C""#)
        || header_window.contains("#[export_name")
        || header_window.contains("macro_rules!")
        || decl_line.contains("macro_rules!")
    {
        signals.push(PenaltySignal::MacroOrFfi);
    }
    if header_window.contains("#[cfg(") {
        signals.push(PenaltySignal::CfgFlag);
    }
    if header_window.contains("reflect") || header_window.contains("#[derive(Serialize") {
        signals.push(PenaltySignal::Reflection);
    }
    if sym.name.starts_with("pad") || sym.name.starts_with("_pad") {
        signals.push(PenaltySignal::PadField);
    }
    if snippet.contains("todo!(")
        || snippet.contains("unimplemented!(")
        || snippet.contains("panic!(")
    {
        signals.push(PenaltySignal::StubOrPanicBody);
    }
    if is_symbol_address_taken(source, &sym.name) {
        signals.push(PenaltySignal::AddressTaken);
    }
    if flags.has_dynamic_imports {
        signals.push(PenaltySignal::DynamicImport);
    }
    if flags.has_parse_errors {
        signals.push(PenaltySignal::ParseErrorPeer);
    }
    signals
}

fn is_crate_export_path(path: &str) -> bool {
    path.ends_with("/lib.rs") || path == "src/lib.rs" || path.ends_with("/index.ts")
}

fn parse_tree(source: &str, lang: Language) -> Option<Tree> {
    let mut parser = Parser::new();
    let grammar = lang.try_grammar()?;
    parser.set_language(&grammar).ok()?;
    parser.parse(source, None)
}

fn rust_inline_test_ranges(path: &str, lang: &LanguageId, source: &str) -> Vec<(usize, usize)> {
    let Some(tree) = (lang.as_builtin() == Some(Language::Rust) && !source.is_empty())
        .then(|| parse_tree(source, Language::Rust))
        .flatten()
    else {
        return Vec::new();
    };
    collect_rust_test_ranges(path, tree.root_node(), source.as_bytes())
}

fn collect_rust_test_ranges(path: &str, root: Node<'_>, bytes: &[u8]) -> Vec<(usize, usize)> {
    if is_in_rust_test_code(path, root, bytes) {
        return vec![(root.start_byte(), root.end_byte())];
    }
    let mut ranges = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if has_test_attribute(node, bytes) {
            ranges.push((node.start_byte(), node.end_byte()));
        } else if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return ranges;
            }
        }
    }
}

fn in_byte_ranges(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    ranges
        .iter()
        .any(|&(r_start, r_end)| start >= r_start && end <= r_end)
}

fn go_package_name(lang: &LanguageId, source: &str) -> Option<String> {
    let tree = (lang.as_builtin() == Some(Language::Go) && !source.is_empty())
        .then(|| parse_tree(source, Language::Go))
        .flatten()?;
    let root = tree.root_node();
    let mut cursor = root.walk();
    root.named_children(&mut cursor)
        .find(|child| child.kind() == "package_clause")
        .and_then(|clause| {
            let mut pkg_cursor = clause.walk();
            clause
                .named_children(&mut pkg_cursor)
                .find(|child| child.kind() != "comment")
        })
        .and_then(|ident| ident.utf8_text(source.as_bytes()).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

fn is_go_library_export(
    path: &str,
    lang: &LanguageId,
    go_package: Option<&str>,
    sym: &IndexedSymbol,
) -> bool {
    lang.as_builtin() == Some(Language::Go)
        && sym.is_public
        && !is_test_path(path)
        && !path.starts_with("internal/")
        && !path.contains("/internal/")
        && go_package.is_some_and(|pkg| !pkg.is_empty() && pkg != "main")
}

fn implementing_type_ranges(lang: &LanguageId, source: &str) -> Vec<(usize, usize)> {
    lang.as_builtin()
        .filter(|builtin| {
            matches!(builtin, Language::TypeScript | Language::Tsx) && !source.is_empty()
        })
        .and_then(|builtin| parse_tree(source, builtin))
        .map_or_else(Vec::new, |tree| {
            collect_ts_implementing_class_ranges(tree.root_node())
        })
}

fn collect_ts_implementing_class_ranges(root: Node<'_>) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if matches!(
            node.kind(),
            "class_declaration" | "abstract_class_declaration" | "class"
        ) && ts_class_has_implements_clause(node)
        {
            ranges.push((node.start_byte(), node.end_byte()));
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return ranges;
            }
        }
    }
}

fn ts_class_has_implements_clause(class_node: Node<'_>) -> bool {
    let mut cursor = class_node.walk();
    class_node
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "class_heritage")
        .any(|heritage| {
            let mut h_cursor = heritage.walk();
            heritage
                .named_children(&mut h_cursor)
                .any(|clause| clause.kind() == "implements_clause")
        })
}

fn attached_header_above(source: &str, line: usize, count: usize) -> String {
    let end = line.saturating_sub(1);
    let start = end.saturating_sub(count);
    let window: Vec<&str> = source
        .lines()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();
    let mut kept = Vec::new();
    for raw in window.into_iter().rev() {
        let trimmed = raw.trim();
        let is_comment =
            trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*');
        let is_item_boundary = trimmed.is_empty()
            || (!is_comment
                && (trimmed.ends_with(';') || trimmed.ends_with('}') || trimmed.ends_with('{')));
        if is_item_boundary {
            break;
        }
        kept.push(raw);
    }
    kept.reverse();
    kept.join("\n")
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub(super) fn is_symbol_address_taken(source: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let bytes = source.as_bytes();
    source.match_indices(name).any(|(start, matched)| {
        let end = start + matched.len();
        let left_ok = start == 0
            || bytes
                .get(start.saturating_sub(1))
                .is_none_or(|&b| !is_ident_byte(b));
        let right_ok = bytes.get(end).is_none_or(|&b| !is_ident_byte(b));
        if !left_ok || !right_ok {
            return false;
        }
        let preceded_by_amp = source.get(..start).is_some_and(|prefix| {
            let trimmed = prefix.trim_end().as_bytes();
            trimmed.ends_with(b"&") && !trimmed.ends_with(b"&&")
        });
        let followed_by_fn_cast = source
            .get(end..)
            .is_some_and(|rest| rest.trim_start().starts_with("as fn("));
        preceded_by_amp || followed_by_fn_cast
    })
}
