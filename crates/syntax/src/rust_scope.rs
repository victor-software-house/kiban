//! Rust test-scope, dedenting-macro, and inline-snapshot classification.

#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::path::is_test_path;

/// Returns true when `path` or any enclosing item is Rust test code.
#[must_use]
pub fn is_in_rust_test_code(path: &str, node: Node<'_>, source: &[u8]) -> bool {
    if is_test_path(path) || root_has_cfg_test_inner_attribute(node, source) {
        return true;
    }
    let mut current = Some(node);
    while let Some(cur) = current {
        if cur.kind() == "attribute_item" {
            if adjacent_cfg_test_attribute(cur, source) {
                return true;
            }
        } else if has_test_attribute(cur, source) {
            return true;
        }
        current = cur.parent();
    }
    false
}

/// Returns true when `node` sits inside an `indoc!`/`dedent!` macro or a
/// `ctl-core` `code_block` inside `doc!`, `skill!`, or `topic!`. Also matches
/// calls nested in outer macros such as `assert_eq!` or `bail!`.
#[must_use]
pub fn is_inside_dedent_macro(node: Node<'_>, source: &[u8]) -> bool {
    node.parent()
        .filter(|p| p.kind() == "token_tree")
        .is_some_and(|token_tree| {
            direct_macro_name(token_tree, source).map_or_else(
                || {
                    is_ctl_code_block_body(token_tree, source)
                        || is_nested_dedent_macro_call(token_tree, source)
                },
                |name| {
                    let leaf = name.rsplit("::").next().unwrap_or(name);
                    is_dedent_macro_leaf(leaf)
                },
            )
        })
}

fn direct_macro_name<'a>(token_tree: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let mac = token_tree
        .parent()
        .filter(|parent| parent.kind() == "macro_invocation")?;
    mac.child_by_field_name("macro")?.utf8_text(source).ok()
}

fn is_nested_dedent_macro_call(token_tree: Node<'_>, source: &[u8]) -> bool {
    // Inside an outer macro's token tree, tree-sitter-rust represents a nested
    // macro call as sibling tokens: `identifier`, `!`, `token_tree`.
    token_tree
        .prev_sibling()
        .filter(|bang| bang.utf8_text(source).ok() == Some("!"))
        .and_then(|bang| bang.prev_sibling())
        .is_some_and(|ident| {
            ident.kind() == "identifier" && ident.utf8_text(source).is_ok_and(is_dedent_macro_leaf)
        })
}

fn is_ctl_code_block_body(body_tree: Node<'_>, source: &[u8]) -> bool {
    let starts_brace = body_tree
        .utf8_text(source)
        .is_ok_and(|text| text.starts_with('{'));
    if !starts_brace {
        return false;
    }
    let kw_node = body_tree.prev_sibling().and_then(|prev| {
        let is_arg_group = prev.kind() == "token_tree"
            && prev
                .utf8_text(source)
                .is_ok_and(|text| text.starts_with('('));
        if is_arg_group {
            (!has_leading_verbatim_arg(prev, source))
                .then(|| prev.prev_sibling())
                .flatten()
        } else {
            Some(prev)
        }
    });
    kw_node.is_some_and(|node| {
        node.kind() == "identifier"
            && node.utf8_text(source).ok() == Some("code_block")
            && is_inside_ctl_doc_macro(body_tree, source)
    })
}

fn has_leading_verbatim_arg(arg_tree: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = arg_tree.walk();
    for child in arg_tree.children(&mut cursor) {
        if child.kind() == "(" {
            continue;
        }
        return child.kind() == "identifier" && child.utf8_text(source).ok() == Some("verbatim");
    }
    false
}

fn is_ctl_doc_leaf(name: &str) -> bool {
    let leaf = name.rsplit("::").next().unwrap_or(name);
    matches!(leaf, "doc" | "skill" | "topic")
}

fn is_inside_ctl_doc_macro(node: Node<'_>, source: &[u8]) -> bool {
    let mut current = node.parent();
    while let Some(cur) = current {
        let matched = match cur.kind() {
            "macro_invocation" => cur
                .child_by_field_name("macro")
                .is_some_and(|mac| mac.utf8_text(source).is_ok_and(is_ctl_doc_leaf)),
            "token_tree" => cur
                .prev_sibling()
                .filter(|bang| bang.utf8_text(source).ok() == Some("!"))
                .and_then(|bang| bang.prev_sibling())
                .is_some_and(|ident| {
                    ident.kind() == "identifier"
                        && ident.utf8_text(source).is_ok_and(is_ctl_doc_leaf)
                }),
            _ => false,
        };
        if matched {
            return true;
        }
        current = cur.parent();
    }
    false
}

fn is_dedent_macro_leaf(leaf: &str) -> bool {
    matches!(
        leaf,
        "indoc" | "formatdoc" | "writedoc" | "printdoc" | "eprintdoc" | "concatdoc" | "dedent"
    )
}

/// Returns true when `node` is an `insta` `@r#"..."#` inline snapshot literal.
#[must_use]
pub fn is_insta_inline_snapshot(node: Node<'_>, source: &[u8]) -> bool {
    let prev_is_at = node
        .prev_sibling()
        .and_then(|sib| sib.utf8_text(source).ok())
        .is_some_and(|text| text == "@");
    if !prev_is_at {
        return false;
    }
    let mut current = node.parent();
    while let Some(cur) = current {
        if cur.kind() == "macro_invocation"
            && let Some(mac) = cur.child_by_field_name("macro")
            && let Ok(name) = mac.utf8_text(source)
        {
            let leaf = name.rsplit("::").next().unwrap_or(name);
            if leaf.starts_with("assert_") && leaf.ends_with("snapshot") {
                return true;
            }
        }
        current = cur.parent();
    }
    false
}

/// Returns true when `item` has an immediate `#[cfg(test)]` or `#[*test]` attr.
#[must_use]
pub fn has_test_attribute(item: Node<'_>, source: &[u8]) -> bool {
    let mut sib = item.prev_sibling();
    while let Some(node) = sib {
        if node.kind() == "attribute_item" {
            if let Ok(text) = node.utf8_text(source)
                && (is_cfg_test_attribute(text)
                    || (item.kind() == "function_item" && is_test_fn_attribute(text)))
            {
                return true;
            }
            sib = node.prev_sibling();
            continue;
        }
        if matches!(node.kind(), "line_comment" | "block_comment") {
            sib = node.prev_sibling();
            continue;
        }
        break;
    }
    false
}

/// Returns true when an outer or inner `#[cfg(...)]` attribute requires `test`
/// or `doctest`.
#[must_use]
pub fn is_cfg_test_attribute(attr_text: &str) -> bool {
    parse_cfg_expr(attr_text).is_some_and(|expr| cfg_expr_requires(expr, TestTarget::TestOrDoctest))
}

/// Returns true when an outer or inner `#[cfg(...)]` attribute requires `test`.
#[must_use]
pub fn is_cfg_test_only_attribute(attr_text: &str) -> bool {
    parse_cfg_expr(attr_text).is_some_and(|expr| cfg_expr_requires(expr, TestTarget::TestOnly))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestTarget {
    TestOrDoctest,
    TestOnly,
}

fn parse_cfg_expr(attr_text: &str) -> Option<&str> {
    let trimmed = attr_text.trim();
    let body = trimmed
        .strip_prefix("#![")
        .or_else(|| trimmed.strip_prefix("#["))
        .and_then(|rest| rest.strip_suffix(']'))
        .map(str::trim)?;
    let after_cfg = body.strip_prefix("cfg")?.trim();
    after_cfg
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
}

/// Returns true when `item` is a function carrying a test attribute such as
/// `#[test]`, `#[rstest]`, or `#[*::test(...)]`.
#[must_use]
pub fn has_test_fn_attribute(item: Node<'_>, source: &[u8]) -> bool {
    if item.kind() != "function_item" {
        return false;
    }
    let mut sib = item.prev_sibling();
    while let Some(node) = sib {
        if node.kind() == "attribute_item" {
            if node.utf8_text(source).is_ok_and(is_test_fn_attribute) {
                return true;
            }
            sib = node.prev_sibling();
            continue;
        }
        if matches!(node.kind(), "line_comment" | "block_comment") {
            sib = node.prev_sibling();
            continue;
        }
        break;
    }
    false
}

fn is_test_fn_attribute(attr_text: &str) -> bool {
    let compact: String = attr_text.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(inner) = compact.strip_prefix("#[").and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    let head = inner.split('(').next().unwrap_or(inner);
    let leaf = head.rsplit("::").next().unwrap_or(head);
    matches!(leaf, "test" | "rstest")
}

fn root_has_cfg_test_inner_attribute(node: Node<'_>, source: &[u8]) -> bool {
    let mut root = node;
    while let Some(parent) = root.parent() {
        root = parent;
    }
    if root.kind() != "source_file" {
        return false;
    }
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        if child.kind() == "inner_attribute_item"
            && let Ok(text) = child.utf8_text(source)
            && is_cfg_test_attribute(text)
        {
            return true;
        }
    }
    false
}

fn adjacent_cfg_test_attribute(attr: Node<'_>, source: &[u8]) -> bool {
    let mut prev = attr.prev_sibling();
    while let Some(node) = prev {
        if node.kind() == "attribute_item" {
            if node.utf8_text(source).is_ok_and(is_cfg_test_attribute) {
                return true;
            }
            prev = node.prev_sibling();
            continue;
        }
        if matches!(node.kind(), "line_comment" | "block_comment") {
            prev = node.prev_sibling();
            continue;
        }
        break;
    }

    let mut next = attr.next_sibling();
    while let Some(node) = next {
        if node.kind() == "attribute_item" {
            if node.utf8_text(source).is_ok_and(is_cfg_test_attribute) {
                return true;
            }
            next = node.next_sibling();
            continue;
        }
        if matches!(node.kind(), "line_comment" | "block_comment") {
            next = node.next_sibling();
            continue;
        }
        break;
    }

    false
}

fn cfg_expr_requires(raw: &str, target: TestTarget) -> bool {
    let expr = raw.trim();
    let direct = match target {
        TestTarget::TestOrDoctest => expr == "test" || expr == "doctest",
        TestTarget::TestOnly => expr == "test",
    };
    direct
        || strip_call(expr, "all").is_some_and(|inner| {
            split_top_level_args(inner)
                .into_iter()
                .any(|part| cfg_expr_requires(part, target))
        })
        || strip_call(expr, "any").is_some_and(|inner| {
            let parts = split_top_level_args(inner);
            !parts.is_empty()
                && parts
                    .into_iter()
                    .all(|part| cfg_expr_requires(part, target))
        })
}

fn strip_call<'a>(expr: &'a str, name: &str) -> Option<&'a str> {
    let rest = expr.strip_prefix(name)?.trim();
    rest.strip_prefix('(')?.strip_suffix(')')
}

/// Splits top-level comma args while skipping nested groups and strings.
#[must_use]
pub fn split_top_level_args(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut start = 0usize;

    for (idx, &byte) in bytes.iter().enumerate() {
        if in_string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                (false, _) => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if let Some(piece) = input.get(start..idx).map(str::trim)
                    && !piece.is_empty()
                {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(tail) = input.get(start..).map(str::trim)
        && !tail.is_empty()
    {
        parts.push(tail);
    }
    parts
}
