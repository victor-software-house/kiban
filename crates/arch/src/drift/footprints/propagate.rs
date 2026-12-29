//! Spreads guard tags across calls and scans error paths for cleanup calls.

use std::collections::{BTreeMap, BTreeSet};

use kiban_syntax::Node;

use super::{call_head_name, slice_text};
use crate::drift::outliers::split_ident_words;

/// View over a function node used when sharing guard tags across calls.
pub(crate) trait GuardNode {
    fn path(&self) -> &str;
    fn symbol(&self) -> &str;
    fn tags(&self) -> &BTreeSet<String>;
    fn tags_mut(&mut self) -> &mut BTreeSet<String>;
    fn callees(&self) -> &BTreeSet<String>;
}

/// Local guard tags and direct calls for one function.
#[derive(Debug, Clone)]
pub(crate) struct CallGuardNode {
    pub(crate) path: String,
    pub(crate) symbol: String,
    pub(crate) tags: BTreeSet<String>,
    pub(crate) callees: BTreeSet<String>,
}

impl GuardNode for CallGuardNode {
    fn path(&self) -> &str {
        &self.path
    }

    fn symbol(&self) -> &str {
        &self.symbol
    }

    fn tags(&self) -> &BTreeSet<String> {
        &self.tags
    }

    fn tags_mut(&mut self) -> &mut BTreeSet<String> {
        &mut self.tags
    }

    fn callees(&self) -> &BTreeSet<String> {
        &self.callees
    }
}

/// Copies guard tags from callees up to callers for at most `max_hops` rounds.
///
/// Same-file matches win first; cross-file matches apply only when all
/// definitions of the callee share the tag.
pub(crate) fn propagate_guard_tags<N: GuardNode>(nodes: &mut [N], max_hops: usize) {
    if max_hops == 0 || nodes.is_empty() {
        return;
    }
    for _ in 0..max_hops {
        let mut by_file_all: BTreeMap<(&str, &str), Vec<&BTreeSet<String>>> = BTreeMap::new();
        let mut by_symbol_all: BTreeMap<&str, Vec<&BTreeSet<String>>> = BTreeMap::new();
        for node in nodes.iter() {
            by_file_all
                .entry((node.path(), node.symbol()))
                .or_default()
                .push(node.tags());
            by_symbol_all
                .entry(node.symbol())
                .or_default()
                .push(node.tags());
        }

        let shared_by_file: BTreeMap<(String, String), BTreeSet<String>> = by_file_all
            .into_iter()
            .filter_map(|((path, sym), sets)| {
                intersect_tag_sets(sets).map(|common| ((path.to_owned(), sym.to_owned()), common))
            })
            .collect();

        let shared_by_symbol: BTreeMap<String, BTreeSet<String>> = by_symbol_all
            .into_iter()
            .filter_map(|(sym, sets)| {
                intersect_tag_sets(sets).map(|common| (sym.to_owned(), common))
            })
            .collect();

        let mut changed = false;
        for node in nodes.iter_mut() {
            let mut additions = Vec::new();
            for callee in node.callees() {
                if callee == node.symbol() {
                    continue;
                }
                let inherited = shared_by_file
                    .get(&(node.path().to_owned(), callee.clone()))
                    .or_else(|| shared_by_symbol.get(callee));
                if let Some(tags) = inherited {
                    for tag in tags {
                        if !node.tags().contains(tag) {
                            additions.push(tag.clone());
                        }
                    }
                }
            }
            for tag in additions {
                changed |= node.tags_mut().insert(tag);
            }
        }
        if !changed {
            break;
        }
    }
}

fn intersect_tag_sets(sets: Vec<&BTreeSet<String>>) -> Option<BTreeSet<String>> {
    let mut iter = sets.into_iter();
    let mut common = iter.next()?.clone();
    for other in iter {
        common.retain(|tag| other.contains(tag));
        if common.is_empty() {
            break;
        }
    }
    (!common.is_empty()).then_some(common)
}

/// Finds the enclosing trait, interface, or base class names for a method.
pub(super) fn extract_enclosing_traits(
    fn_node: Node<'_>,
    symbol: &str,
    bytes: &[u8],
) -> Vec<String> {
    if is_non_interface_member(fn_node, symbol, bytes) {
        return Vec::new();
    }
    let mut cursor = fn_node.parent();
    while let Some(node) = cursor {
        match node.kind() {
            "impl_item" => {
                return node
                    .child_by_field_name("trait")
                    .and_then(|t| slice_text(t, bytes))
                    .and_then(clean_trait_ident)
                    .into_iter()
                    .collect();
            }
            "class_declaration" | "abstract_class_declaration" | "class" => {
                return extract_ts_implements_names(node, bytes);
            }
            "class_definition" => {
                return extract_py_base_names(node, bytes);
            }
            "function_item"
            | "function_declaration"
            | "method_declaration"
            | "method_definition"
            | "function_definition"
            | "arrow_function"
            | "closure_expression"
            | "source_file"
            | "program"
            | "mod_item"
            | "module" => return Vec::new(),
            _ => {}
        }
        cursor = node.parent();
    }
    Vec::new()
}

fn is_non_interface_member(fn_node: Node<'_>, symbol: &str, bytes: &[u8]) -> bool {
    let mut walk = fn_node.walk();
    let is_py_dunder = symbol.starts_with("__") && symbol.ends_with("__");
    matches!(symbol, "constructor" | "__init__")
        || symbol.starts_with('#')
        || (fn_node.kind() == "function_definition" && symbol.starts_with('_') && !is_py_dunder)
        || fn_node.children(&mut walk).any(|child| {
            child.kind() == "accessibility_modifier"
                && slice_text(child, bytes)
                    .is_some_and(|raw| matches!(raw.trim(), "private" | "protected"))
        })
}

fn extract_ts_implements_names(class_node: Node<'_>, bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut walk = class_node.walk();
    for child in class_node.named_children(&mut walk) {
        if child.kind() != "class_heritage" {
            continue;
        }
        let mut hc = child.walk();
        for clause in child.named_children(&mut hc) {
            if clause.kind() != "implements_clause" {
                continue;
            }
            let mut tc = clause.walk();
            for ty in clause.named_children(&mut tc) {
                if let Some(ident) = slice_text(ty, bytes).and_then(clean_trait_ident)
                    && !out.contains(&ident)
                {
                    out.push(ident);
                }
            }
        }
    }
    out
}

fn extract_py_base_names(class_node: Node<'_>, bytes: &[u8]) -> Vec<String> {
    let Some(supers) = class_node.child_by_field_name("superclasses") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut walk = supers.walk();
    for base in supers.named_children(&mut walk) {
        if matches!(base.kind(), "keyword_argument" | "comment") {
            continue;
        }
        if let Some(ident) = slice_text(base, bytes).and_then(clean_trait_ident)
            && !matches!(ident.as_str(), "object" | "ABC" | "Protocol" | "Generic")
            && !out.contains(&ident)
        {
            out.push(ident);
        }
    }
    out
}

fn clean_trait_ident(raw: &str) -> Option<String> {
    let no_generics = raw.split('<').next().unwrap_or(raw).trim();
    let tail = no_generics
        .rsplit("::")
        .next()
        .unwrap_or(no_generics)
        .trim();
    let tail = tail.rsplit('.').next().unwrap_or(tail).trim();
    let ident: String = tail
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!ident.is_empty()).then_some(ident)
}

/// Scans `fn_node` for error branches and cleanup calls (`rollback`, `release`,
/// `close`, `metric`, `log`).
pub(super) fn scan_error_paths(fn_node: Node<'_>, bytes: &[u8]) -> (bool, BTreeSet<String>) {
    let mut has_error_path = false;
    let mut actions = BTreeSet::new();
    let mut cursor = fn_node.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "try_expression" => {
                has_error_path = true;
            }
            "catch_clause" | "except_clause" => {
                has_error_path = true;
                collect_cleanup_calls(node, bytes, &mut actions);
            }
            "finally_clause" | "defer_statement" => {
                collect_cleanup_calls(node, bytes, &mut actions);
            }
            "match_arm" => {
                if let Some(pat) = node.child_by_field_name("pattern")
                    && slice_text(pat, bytes).is_some_and(pattern_matches_err)
                {
                    has_error_path = true;
                    if let Some(val) = node.child_by_field_name("value") {
                        collect_cleanup_calls(val, bytes, &mut actions);
                    }
                }
            }
            "if_expression" | "if_statement" => {
                if let Some(cond) = node.child_by_field_name("condition")
                    && slice_text(cond, bytes).is_some_and(condition_checks_err)
                {
                    has_error_path = true;
                    if let Some(body) = node.child_by_field_name("consequence") {
                        collect_cleanup_calls(body, bytes, &mut actions);
                    }
                }
            }
            "call_expression" => {
                if let Some(callee) = call_head_name(node, bytes) {
                    match callee.as_str() {
                        "map_err" | "inspect_err" => {
                            has_error_path = true;
                            if let Some(args) = node.child_by_field_name("arguments") {
                                collect_cleanup_calls(args, bytes, &mut actions);
                            }
                        }
                        "or_else" | "unwrap_or_else" => {
                            if let Some(args) = node.child_by_field_name("arguments") {
                                let before = actions.len();
                                collect_cleanup_calls(args, bytes, &mut actions);
                                if actions.len() > before || args_have_parameterized_closure(args) {
                                    has_error_path = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return (has_error_path, actions);
            }
        }
    }
}

fn args_have_parameterized_closure(args: Node<'_>) -> bool {
    let mut walk = args.walk();
    args.named_children(&mut walk).any(|arg| {
        arg.kind() == "closure_expression"
            && arg
                .child_by_field_name("parameters")
                .is_some_and(|params| params.named_child_count() > 0)
    })
}

fn pattern_matches_err(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| tok == "Err")
}

fn condition_checks_err(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    (lower.contains("!= nil") && lower.contains("err"))
        || text.contains("is_err()")
        || pattern_matches_err(text)
}

fn collect_cleanup_calls(subtree: Node<'_>, bytes: &[u8], out: &mut BTreeSet<String>) {
    let mut cursor = subtree.walk();
    loop {
        let node = cursor.node();
        if matches!(
            node.kind(),
            "call_expression" | "function_call" | "call" | "macro_invocation"
        ) && let Some(callee) = call_head_name(node, bytes)
        {
            classify_cleanup_action(&callee, out);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == subtree.id() {
                return;
            }
        }
    }
}

fn classify_cleanup_action(callee: &str, out: &mut BTreeSet<String>) {
    let callee_lower = callee.to_ascii_lowercase();
    if callee_lower.contains("rollback")
        || callee_lower.contains("revert")
        || callee_lower.contains("abort")
        || callee_lower.contains("compensate")
    {
        out.insert("cleanup:rollback".to_owned());
    }
    if callee_lower.contains("release")
        || callee_lower.contains("unlock")
        || callee_lower.contains("dispose")
    {
        out.insert("cleanup:release".to_owned());
    }
    if callee_lower.contains("close")
        || callee_lower.contains("disconnect")
        || callee_lower.contains("cancel")
    {
        out.insert("cleanup:close".to_owned());
    }
    if callee_lower.contains("metric")
        || callee_lower.contains("counter")
        || callee_lower.contains("record_error")
        || callee_lower.contains("increment")
    {
        out.insert("cleanup:metric".to_owned());
    }
    let words = split_ident_words(callee);
    let is_log_call = matches!(
        callee_lower.as_str(),
        "log" | "logf" | "logln" | "logerror" | "logwarn" | "error" | "warn" | "eprintln"
    ) || words.first().is_some_and(|w| w == "log")
        || words.last().is_some_and(|w| w == "log");
    if is_log_call {
        out.insert("cleanup:log".to_owned());
    }
}
