//! Reads call-site context bags and wrapper tags from syntax trees.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, mem,
    path::Path,
};

use kiban_core::diagnostic::Span;
use kiban_index::FileIndexEntry;
#[cfg(test)]
use kiban_syntax::lang::Language;
use kiban_syntax::{Node, Parser, path::is_test_path};

use super::CallSiteBag;
use crate::drift::{
    config::DriftConfig,
    footprints::{CallGuardNode, propagate_guard_tags},
};

/// Reads call-site context bags for every call in `entries`.
#[must_use]
pub fn extract_call_site_bags(repo_root: &Path, entries: &[FileIndexEntry]) -> Vec<CallSiteBag> {
    let cfg = DriftConfig {
        include_tests: true,
        ..DriftConfig::default()
    };
    extract_call_site_bags_for_config(repo_root, entries, &cfg)
}

/// Per-file AST-extracted call sites and enclosing function call graphs,
/// reusable across repeated queries while content hashes stay unchanged.
#[derive(Debug, Clone)]
pub struct FileCallSiteExtraction {
    bags: Vec<CallSiteBag>,
    bag_owners: Vec<Option<usize>>,
    fn_nodes: Vec<CallGuardNode>,
}

impl FileCallSiteExtraction {
    /// Returns direct callees invoked by functions in this file that call at
    /// least one symbol in `targets`.
    #[must_use]
    pub fn callees_of_callers(&self, targets: &BTreeSet<String>) -> BTreeSet<String> {
        self.fn_nodes
            .iter()
            .filter(|node| node.callees.iter().any(|callee| targets.contains(callee)))
            .flat_map(|node| node.callees.iter().cloned())
            .collect()
    }

    /// Returns direct callees invoked by functions in this file whose symbol
    /// name appears in `fn_names`.
    #[must_use]
    pub fn callees_of_functions(&self, fn_names: &BTreeSet<String>) -> BTreeSet<String> {
        self.fn_nodes
            .iter()
            .filter(|node| fn_names.contains(&node.symbol))
            .flat_map(|node| node.callees.iter().cloned())
            .collect()
    }
}

/// Extracts per-file call-site context bags and function call graphs for one
/// indexed file, skipping test files when `config.include_tests` is `false`.
#[must_use]
pub fn extract_file_call_sites(
    repo_root: &Path,
    entry: &FileIndexEntry,
    config: &DriftConfig,
) -> Option<FileCallSiteExtraction> {
    let mut parser = Parser::new();
    extract_file_call_sites_with_parser(&mut parser, repo_root, entry, config)
}

/// Propagates transitive guards across extracted per-file call-site batches
/// and returns all finalized [`CallSiteBag`]s.
#[must_use]
pub fn finalize_extracted_call_bags(
    files: &[&FileCallSiteExtraction],
    config: &DriftConfig,
) -> Vec<CallSiteBag> {
    let mut bags = Vec::new();
    let mut bag_owners = Vec::new();
    let mut fn_nodes = Vec::new();
    for file in files {
        let base = fn_nodes.len();
        bags.extend(file.bags.iter().cloned());
        bag_owners.extend(file.bag_owners.iter().map(|opt| opt.map(|idx| base + idx)));
        fn_nodes.extend(file.fn_nodes.iter().cloned());
    }
    finalize_call_bags(bags, bag_owners, fn_nodes, config)
}

fn extract_file_call_sites_with_parser(
    parser: &mut Parser,
    repo_root: &Path,
    entry: &FileIndexEntry,
    config: &DriftConfig,
) -> Option<FileCallSiteExtraction> {
    if !config.include_tests && is_test_path(&entry.path) {
        return None;
    }
    let source = fs::read_to_string(repo_root.join(&entry.path)).ok()?;
    let grammar = entry.lang.try_grammar()?;
    parser.set_language(&grammar).ok()?;
    let tree = parser.parse(&source, None)?;
    let mut bags = Vec::new();
    let mut bag_owners = Vec::new();
    let mut fn_nodes = Vec::new();
    collect_call_bags(
        tree.root_node(),
        &entry.path,
        &source,
        &mut bags,
        &mut bag_owners,
        &mut fn_nodes,
    );
    Some(FileCallSiteExtraction {
        bags,
        bag_owners,
        fn_nodes,
    })
}

/// Reads call-site bags for `entries`, skipping tests when `include_tests` is
/// `false`.
#[must_use]
pub fn extract_call_site_bags_for_config(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &DriftConfig,
) -> Vec<CallSiteBag> {
    let mut parser = Parser::new();
    let extracted: Vec<FileCallSiteExtraction> = entries
        .iter()
        .filter_map(|entry| {
            extract_file_call_sites_with_parser(&mut parser, repo_root, entry, config)
        })
        .collect();
    let refs: Vec<&FileCallSiteExtraction> = extracted.iter().collect();
    finalize_extracted_call_bags(&refs, config)
}

/// Reads call-site bags from in-memory `(path, lang, source)` slices and shares
/// guards across calls.
#[cfg(test)]
#[must_use]
pub(super) fn extract_call_site_bags_from_sources(
    sources: &[(&str, Language, &str)],
    config: &DriftConfig,
) -> Vec<CallSiteBag> {
    let mut parser = Parser::new();
    let mut bags = Vec::new();
    let mut bag_owners: Vec<Option<usize>> = Vec::new();
    let mut fn_nodes: Vec<CallGuardNode> = Vec::new();
    for &(path, lang, source) in sources {
        if !config.include_tests && is_test_path(path) {
            continue;
        }
        let Some(grammar) = lang.try_grammar() else {
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(source, None) else {
            continue;
        };
        collect_call_bags(
            tree.root_node(),
            path,
            source,
            &mut bags,
            &mut bag_owners,
            &mut fn_nodes,
        );
    }
    finalize_call_bags(bags, bag_owners, fn_nodes, config)
}

fn finalize_call_bags(
    mut bags: Vec<CallSiteBag>,
    bag_owners: Vec<Option<usize>>,
    mut fn_nodes: Vec<CallGuardNode>,
    config: &DriftConfig,
) -> Vec<CallSiteBag> {
    if config.transitive_guard_hops > 0 && !fn_nodes.is_empty() {
        for node in &mut fn_nodes {
            node.tags.retain(|tag| tag == "WRAP:auth");
        }
        propagate_guard_tags(&mut fn_nodes, config.transitive_guard_hops);
        for (bag, owner_idx) in bags.iter_mut().zip(bag_owners) {
            if let Some(idx) = owner_idx
                && let Some(node) = fn_nodes.get(idx)
            {
                bag.tags.extend(node.tags.iter().cloned());
            }
        }
    }
    bags
}

fn collect_call_bags(
    root: Node<'_>,
    path: &str,
    source: &str,
    out: &mut Vec<CallSiteBag>,
    bag_owners: &mut Vec<Option<usize>>,
    fn_nodes: &mut Vec<CallGuardNode>,
) {
    let bytes = source.as_bytes();
    let mut fn_index: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if is_fn_node(node.kind())
            && let Some(name_node) = node.child_by_field_name("name")
            && let Some(fn_name) = slice_text(name_node, bytes).map(|s| s.trim().to_owned())
            && !fn_name.is_empty()
        {
            let idx = fn_nodes.len();
            fn_nodes.push(CallGuardNode {
                path: path.to_owned(),
                symbol: fn_name,
                tags: BTreeSet::new(),
                callees: BTreeSet::new(),
            });
            fn_index.insert(node.id(), idx);
        }
        if is_call_node(node.kind())
            && let Some(callee) = extract_callee_name(node, bytes)
        {
            let owner_idx = enclosing_fn_id(node).and_then(|id| fn_index.get(&id).copied());
            if let Some(idx) = owner_idx
                && let Some(fn_node) = fn_nodes.get_mut(idx)
            {
                if is_auth_guard_callee(&callee) {
                    fn_node.tags.insert("WRAP:auth".to_owned());
                }
                fn_node.callees.insert(callee.clone());
            }
            let tags = build_context_tags(node, bytes);
            let start = node.start_position();
            let end = node.end_position();
            out.push(CallSiteBag {
                symbol: callee,
                path: path.to_owned(),
                line: start.row + 1,
                span: Span {
                    line: start.row + 1,
                    column: start.column + 1,
                    end_line: end.row + 1,
                    end_column: end.column + 1,
                    byte_start: node.start_byte(),
                    byte_end: node.end_byte(),
                },
                tags,
            });
            bag_owners.push(owner_idx);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn is_auth_guard_callee(callee: &str) -> bool {
    split_ident_words(callee).into_iter().any(|word| {
        matches!(
            word.as_str(),
            "auth"
                | "authn"
                | "authz"
                | "authorize"
                | "authorized"
                | "authorization"
                | "authenticate"
                | "authenticated"
                | "authentication"
                | "permission"
                | "permissions"
                | "perm"
                | "perms"
                | "rbac"
                | "acl"
                | "jwt"
        )
    })
}

pub(crate) fn split_ident_words(ident: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in ident.chars() {
        if !ch.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                words.push(mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            words.push(mem::take(&mut cur));
        }
        prev_lower = ch.is_ascii_lowercase();
        cur.push(ch.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn is_fn_node(kind: &str) -> bool {
    matches!(
        kind,
        "function_item"
            | "function_declaration"
            | "method_declaration"
            | "method_definition"
            | "function_definition"
    )
}

fn enclosing_fn_id(node: Node<'_>) -> Option<usize> {
    let mut cursor = node.parent();
    while let Some(cur) = cursor {
        if is_fn_node(cur.kind()) {
            return Some(cur.id());
        }
        cursor = cur.parent();
    }
    None
}

fn build_context_tags(node: Node<'_>, bytes: &[u8]) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    if let Some(parent) = node.parent() {
        tags.insert(format!("PARENT:{}", parent.kind()));
        tags.insert(format!("USAGE:{}", classify_usage(parent.kind())));
        if let Some(grand) = parent.parent() {
            tags.insert(format!("GRANDPARENT:{}", grand.kind()));
        }
    }
    if let Some(prev) = node.prev_named_sibling() {
        tags.insert(format!("PREV:{}", prev.kind()));
    }
    if let Some(next) = node.next_named_sibling() {
        tags.insert(format!("NEXT:{}", next.kind()));
    }

    // Walk enclosing ancestors up to the enclosing function boundary,
    // never crossing into file/module roots where sibling functions live.
    let mut ancestor = node.parent();
    let mut outermost_scope: Option<Node<'_>> = None;
    let mut depth = 0usize;
    while let Some(cur) = ancestor {
        if depth >= 6 {
            break;
        }
        let kind = cur.kind();
        if matches!(
            kind,
            "source_file"
                | "program"
                | "chunk"
                | "module"
                | "translation_unit"
                | "mod_item"
                | "impl_item"
        ) {
            break;
        }
        outermost_scope = Some(cur);
        if let Some(ctx) = classify_context(kind) {
            tags.insert(format!("CONTEXT:{ctx}"));
        }
        if matches!(kind, "try_expression" | "try_statement") {
            tags.insert("WRAP:error_check".to_owned());
        }
        if matches!(
            kind,
            "function_item"
                | "function_declaration"
                | "method_declaration"
                | "method_definition"
                | "function_definition"
        ) {
            break;
        }
        ancestor = cur.parent();
        depth += 1;
    }
    if let Some(scope) = outermost_scope
        && let Some(text) = slice_text(scope, bytes)
    {
        collect_wrapper_tags(text, &mut tags);
    }
    tags
}

pub(super) fn collect_wrapper_tags(text: &str, tags: &mut BTreeSet<String>) {
    if contains_ascii_ci(text, b"timeout") || contains_ascii_ci(text, b"deadline") {
        tags.insert("WRAP:timeout".to_owned());
    }
    if contains_ascii_ci(text, b"retry") || contains_ascii_ci(text, b"backoff") {
        tags.insert("WRAP:retry".to_owned());
    }
    if contains_ascii_ci(text, b"lock")
        || contains_ascii_ci(text, b"mutex")
        || contains_ascii_ci(text, b"guard")
    {
        tags.insert("WRAP:lock".to_owned());
    }
    if text_has_auth_word(text) || contains_ascii_ci(text, b"check_perm") {
        tags.insert("WRAP:auth".to_owned());
    }
    if contains_ascii_ci(text, b"err != nil")
        || contains_ascii_ci(text, b"catch")
        || contains_ascii_ci(text, b"except")
    {
        tags.insert("WRAP:error_check".to_owned());
    }
}

fn text_has_auth_word(text: &str) -> bool {
    text.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .any(is_auth_guard_callee)
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .as_bytes()
            .windows(needle.len())
            .any(|win| win.eq_ignore_ascii_case(needle))
}

fn is_call_node(kind: &str) -> bool {
    matches!(kind, "call_expression" | "function_call" | "call")
}

fn extract_callee_name(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let target = node
        .child_by_field_name("function")
        .or_else(|| node.named_child(0))?;
    let raw = slice_text(target, bytes)?.trim();
    let tail = raw
        .rsplit(['.', ':'])
        .next()
        .unwrap_or(raw)
        .trim_end_matches('!');
    let clean: String = tail
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!clean.is_empty()).then_some(clean)
}

const USAGE_PATTERNS: &[(&[&str], &str)] = &[
    (&["return"], "return"),
    (&["assign", "let"], "assign"),
    (&["argument"], "arg"),
];

const CONTEXT_PATTERNS: &[(&[&str], &str)] = &[
    (&["if_", "if_statement"], "if"),
    (&["for", "while", "loop"], "loop"),
    (&["try", "catch"], "try"),
    (&["match", "switch"], "match"),
];

fn classify_usage(parent_kind: &str) -> &'static str {
    USAGE_PATTERNS
        .iter()
        .find_map(|&(needles, label)| {
            needles
                .iter()
                .any(|needle| parent_kind.contains(needle))
                .then_some(label)
        })
        .unwrap_or("call")
}

fn classify_context(kind: &str) -> Option<&'static str> {
    CONTEXT_PATTERNS.iter().find_map(|&(needles, label)| {
        needles
            .iter()
            .any(|needle| kind.contains(needle))
            .then_some(label)
    })
}

fn slice_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|s| str::from_utf8(s).ok())
}
