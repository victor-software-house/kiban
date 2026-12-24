//! Native `rust/no-test-case-loop` parity rule.

use globset::GlobSet;
use kiban_core::diagnostic::Diagnostic;
use kiban_syntax::Node;
use kiban_syntax::rust_scope::{has_test_fn_attribute, is_in_rust_test_code};

use crate::rules::push_error_diag;

const ITERATOR_ADAPTERS: &[&str] = &[
    "iter",
    "into_iter",
    "enumerate",
    "copied",
    "cloned",
    "rev",
    "filter",
    "zip",
    "skip",
    "take",
    "chain",
    "filter_map",
    "inspect",
];

pub(super) fn check_no_test_case_loop_for(
    excluded: &GlobSet,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if excluded.is_match(path) {
        return;
    }
    let Some(val) = node.child_by_field_name("value") else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        return;
    };

    if let Some(enclosing_fn) = enclosing_function(node) {
        if has_test_fn_attribute(enclosing_fn, source) {
            if is_case_iterable(val, node, source) {
                if subtree_has_assert_or_err(body, source) {
                    emit_loop_diag(path, node, out);
                    return;
                }
                if let Some(agg) = find_pushed_ident(body, source)
                    && enclosing_block_has_snapshot_join(node, &agg, source)
                {
                    emit_loop_diag(path, node, out);
                }
            }
        } else if is_in_rust_test_code(path, node, source)
            && let Some(param_name) = tuple_slice_case_param(enclosing_fn, source)
            && iter_root_ident(val, source) == Some(param_name.as_str())
            && subtree_has_assert_macro(body, source)
        {
            emit_loop_diag(path, node, out);
        }
    }
}

pub(super) fn check_no_test_case_loop_let(
    excluded: &GlobSet,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if excluded.is_match(path) || !in_test_fn(node, source) {
        return;
    }
    let Some(pat) = node.child_by_field_name("pattern") else {
        return;
    };
    if pat.kind() != "identifier" {
        return;
    }
    let Ok(agg_name) = pat.utf8_text(source) else {
        return;
    };
    let Some(value) = node.child_by_field_name("value") else {
        return;
    };
    if !subtree_has_map_over_case_list(value, node, source) {
        return;
    }
    if enclosing_block_has_snapshot_join(node, agg_name, source)
        || enclosing_block_has_assert_ident(node, agg_name, source)
    {
        emit_loop_diag(path, node, out);
    }
}

pub(super) fn check_no_test_case_loop_macro(
    excluded: &GlobSet,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if excluded.is_match(path) || !in_test_fn(node, source) || !is_snapshot_macro(node, source) {
        return;
    }
    let mut cursor = node.walk();
    let Some(tt) = node
        .children(&mut cursor)
        .find(|c| c.kind() == "token_tree")
    else {
        return;
    };
    let Ok(text) = tt.utf8_text(source) else {
        return;
    };
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(r#".join("\n")"#)
        && (compact.contains("].iter()")
            || compact.contains("].into_iter()")
            || compact.contains("vec!["))
        && (compact.contains(".map(") || compact.contains(".flat_map("))
    {
        emit_loop_diag(path, node, out);
    }
}

fn emit_loop_diag(path: &str, node: Node<'_>, out: &mut Vec<Diagnostic>) {
    push_error_diag(
        path,
        node,
        "rust/no-test-case-loop",
        "Test iterates over a case table or joins case outputs instead of using rstest",
        "Use #[rstest] with #[case::name(...)] / #[values(...)] or insta::glob! over fixtures.",
        out,
    );
}

fn enclosing_function(node: Node<'_>) -> Option<Node<'_>> {
    let mut parent = node.parent();
    while let Some(cur) = parent {
        if cur.kind() == "function_item" {
            return Some(cur);
        }
        parent = cur.parent();
    }
    None
}

fn in_test_fn(node: Node<'_>, source: &[u8]) -> bool {
    enclosing_function(node).is_some_and(|fn_node| has_test_fn_attribute(fn_node, source))
}

fn is_case_list_literal(node: Node<'_>, source: &[u8]) -> bool {
    match node.kind() {
        "array_expression" => true,
        "reference_expression" => node
            .child_by_field_name("value")
            .is_some_and(|v| v.kind() == "array_expression"),
        "macro_invocation" => node
            .child_by_field_name("macro")
            .and_then(|m| m.utf8_text(source).ok())
            .is_some_and(|name| matches!(name, "vec" | "std::vec" | "alloc::vec")),
        _ => false,
    }
}

fn is_case_iterable(expr: Node<'_>, scope_node: Node<'_>, source: &[u8]) -> bool {
    if is_case_list_literal(expr, source) {
        return true;
    }
    if expr.kind() == "identifier"
        && expr
            .utf8_text(source)
            .is_ok_and(|name| has_enclosing_case_list_binding(scope_node, name, source))
    {
        return true;
    }
    if expr.kind() == "reference_expression"
        && let Some(inner) = expr.child_by_field_name("value")
        && inner.kind() == "identifier"
        && inner
            .utf8_text(source)
            .is_ok_and(|name| has_enclosing_case_list_binding(scope_node, name, source))
    {
        return true;
    }
    if expr.kind() == "call_expression"
        && let Some(func) = expr.child_by_field_name("function")
        && func.kind() == "field_expression"
        && let Some(method) = func
            .child_by_field_name("field")
            .and_then(|f| f.utf8_text(source).ok())
        && ITERATOR_ADAPTERS.contains(&method)
        && let Some(recv) = func.child_by_field_name("value")
    {
        return is_case_iterable(recv, scope_node, source);
    }
    false
}

fn has_enclosing_case_list_binding(node: Node<'_>, name: &str, source: &[u8]) -> bool {
    let mut parent = node.parent();
    while let Some(scope) = parent {
        let mut cursor = scope.walk();
        for child in scope.named_children(&mut cursor) {
            let matched = match child.kind() {
                "let_declaration" => {
                    child
                        .child_by_field_name("pattern")
                        .and_then(|p| p.utf8_text(source).ok())
                        == Some(name)
                        && child
                            .child_by_field_name("value")
                            .is_some_and(|v| is_case_list_literal(v, source))
                }
                "const_item" => {
                    child
                        .child_by_field_name("name")
                        .and_then(|n| n.utf8_text(source).ok())
                        == Some(name)
                        && child
                            .child_by_field_name("value")
                            .is_some_and(|v| is_case_list_literal(v, source))
                }
                _ => false,
            };
            if matched {
                return true;
            }
        }
        parent = scope.parent();
    }
    false
}

fn subtree_has_assert_macro(root: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "macro_invocation" && is_assert_macro(cur, source) {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn subtree_has_assert_or_err(root: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        match cur.kind() {
            "macro_invocation" if is_assert_macro(cur, source) || is_panic_macro(cur, source) => {
                return true;
            }
            "call_expression"
                if cur
                    .child_by_field_name("function")
                    .filter(|f| f.kind() == "field_expression")
                    .and_then(|f| f.child_by_field_name("field"))
                    .and_then(|id| id.utf8_text(source).ok())
                    .is_some_and(|m| matches!(m, "unwrap_err" | "expect_err")) =>
            {
                return true;
            }
            _ => {}
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn is_assert_macro(mac: Node<'_>, source: &[u8]) -> bool {
    let Some(name) = mac
        .child_by_field_name("macro")
        .and_then(|m| m.utf8_text(source).ok())
    else {
        return false;
    };
    let leaf = name.rsplit("::").next().unwrap_or(name);
    matches!(
        leaf,
        "assert"
            | "assert_eq"
            | "assert_ne"
            | "assert_matches"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
    ) || (leaf.starts_with("assert_") && leaf.ends_with("snapshot"))
}

fn is_panic_macro(mac: Node<'_>, source: &[u8]) -> bool {
    mac.child_by_field_name("macro")
        .and_then(|m| m.utf8_text(source).ok())
        .is_some_and(|name| matches!(name, "panic" | "core::panic" | "std::panic"))
}

fn is_snapshot_macro(mac: Node<'_>, source: &[u8]) -> bool {
    mac.child_by_field_name("macro")
        .and_then(|m| m.utf8_text(source).ok())
        .is_some_and(|name| matches!(name, "assert_snapshot" | "insta::assert_snapshot"))
}

fn find_pushed_ident(body: Node<'_>, source: &[u8]) -> Option<String> {
    let mut stack = vec![body];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "call_expression"
            && let Some(func) = cur.child_by_field_name("function")
            && func.kind() == "field_expression"
            && func
                .child_by_field_name("field")
                .and_then(|f| f.utf8_text(source).ok())
                == Some("push")
            && let Some(recv) = func.child_by_field_name("value")
            && recv.kind() == "identifier"
            && let Ok(name) = recv.utf8_text(source)
        {
            return Some(name.to_owned());
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    None
}

fn subtree_has_map_over_case_list(expr: Node<'_>, scope_node: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "call_expression"
            && let Some(func) = cur.child_by_field_name("function")
            && func.kind() == "field_expression"
            && func
                .child_by_field_name("field")
                .and_then(|f| f.utf8_text(source).ok())
                .is_some_and(|m| matches!(m, "map" | "flat_map"))
            && let Some(recv) = func.child_by_field_name("value")
            && is_case_iterable(recv, scope_node, source)
        {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn enclosing_block_has_snapshot_join(node: Node<'_>, agg: &str, source: &[u8]) -> bool {
    let needle = format!(r#"{agg}.join("\n")"#);
    let mut parent = node.parent();
    while let Some(cur) = parent {
        if cur.kind() == "block" {
            let mut stack = vec![cur];
            while let Some(item) = stack.pop() {
                if item.kind() == "macro_invocation"
                    && is_snapshot_macro(item, source)
                    && let Ok(raw) = item.utf8_text(source)
                {
                    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
                    if compact.contains(&needle) {
                        return true;
                    }
                }
                let mut cursor = item.walk();
                for child in item.named_children(&mut cursor) {
                    stack.push(child);
                }
            }
        }
        parent = cur.parent();
    }
    false
}

fn enclosing_block_has_assert_ident(node: Node<'_>, agg: &str, source: &[u8]) -> bool {
    let mut parent = node.parent();
    while let Some(cur) = parent {
        if cur.kind() == "block" {
            let mut stack = vec![cur];
            while let Some(item) = stack.pop() {
                if item.kind() == "macro_invocation"
                    && is_assert_macro(item, source)
                    && token_tree_contains_ident(item, agg, source)
                {
                    return true;
                }
                let mut cursor = item.walk();
                for child in item.named_children(&mut cursor) {
                    stack.push(child);
                }
            }
        }
        parent = cur.parent();
    }
    false
}

fn token_tree_contains_ident(mac: Node<'_>, ident: &str, source: &[u8]) -> bool {
    let mut stack = vec![mac];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "identifier" && cur.utf8_text(source).ok() == Some(ident) {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn tuple_slice_case_param(fn_node: Node<'_>, source: &[u8]) -> Option<String> {
    let params = fn_node.child_by_field_name("parameters")?;
    let mut cursor = params.walk();
    for param in params.named_children(&mut cursor) {
        if param.kind() != "parameter" {
            continue;
        }
        let Some(ty) = param.child_by_field_name("type") else {
            continue;
        };
        let is_tuple_slice = match ty.kind() {
            "array_type" => ty
                .child_by_field_name("element")
                .is_some_and(|e| e.kind() == "tuple_type"),
            "reference_type" => ty
                .child_by_field_name("type")
                .filter(|t| matches!(t.kind(), "array_type" | "slice_type"))
                .and_then(|t| {
                    t.child_by_field_name("element")
                        .or_else(|| t.named_child(0))
                })
                .is_some_and(|e| e.kind() == "tuple_type"),
            _ => false,
        };
        if is_tuple_slice
            && let Some(name) = param
                .child_by_field_name("pattern")
                .and_then(|p| p.utf8_text(source).ok())
        {
            return Some(name.to_owned());
        }
    }
    None
}

fn iter_root_ident<'a>(expr: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    match expr.kind() {
        "identifier" => expr.utf8_text(source).ok(),
        "call_expression" => expr
            .child_by_field_name("function")
            .filter(|f| f.kind() == "field_expression")
            .and_then(|f| f.child_by_field_name("value"))
            .filter(|v| v.kind() == "identifier")
            .and_then(|v| v.utf8_text(source).ok()),
        _ => None,
    }
}
