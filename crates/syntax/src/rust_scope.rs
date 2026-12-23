//! Rust test-scope, dedenting-macro, and inline-snapshot classification.

use tree_sitter::Node;

/// Returns true when `path` or any enclosing item is Rust test code.
#[must_use]
pub fn is_in_rust_test_code(path: &str, node: Node<'_>, source: &[u8]) -> bool {
    if is_test_file_path(path) {
        return true;
    }
    if root_has_cfg_test_inner_attribute(node, source) {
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
    let Some(token_tree) = node.parent() else {
        return false;
    };
    if token_tree.kind() != "token_tree" {
        return false;
    }
    if let Some(mac) = token_tree.parent()
        && mac.kind() == "macro_invocation"
        && let Some(name_node) = mac.child_by_field_name("macro")
        && let Ok(name) = name_node.utf8_text(source)
    {
        let leaf = name.rsplit("::").next().unwrap_or(name);
        return is_dedent_macro_leaf(leaf);
    }
    if is_ctl_code_block_body(token_tree, source) {
        return true;
    }
    // Inside an outer macro's token tree, tree-sitter-rust represents a nested
    // macro call as sibling tokens: `identifier`, `!`, `token_tree`.
    let Some(bang) = token_tree.prev_sibling() else {
        return false;
    };
    if bang.utf8_text(source).ok() != Some("!") {
        return false;
    }
    let Some(ident) = bang.prev_sibling() else {
        return false;
    };
    ident.kind() == "identifier" && ident.utf8_text(source).is_ok_and(is_dedent_macro_leaf)
}

fn is_ctl_code_block_body(body_tree: Node<'_>, source: &[u8]) -> bool {
    if !body_tree
        .utf8_text(source)
        .is_ok_and(|text| text.starts_with('{'))
    {
        return false;
    }
    let Some(prev) = body_tree.prev_sibling() else {
        return false;
    };
    let kw_node = if prev.kind() == "token_tree"
        && prev
            .utf8_text(source)
            .is_ok_and(|text| text.starts_with('('))
    {
        if has_leading_verbatim_arg(prev, source) {
            return false;
        }
        let Some(before_args) = prev.prev_sibling() else {
            return false;
        };
        before_args
    } else {
        prev
    };
    if kw_node.kind() != "identifier" || kw_node.utf8_text(source).ok() != Some("code_block") {
        return false;
    }
    is_inside_ctl_doc_macro(body_tree, source)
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
        if cur.kind() == "macro_invocation"
            && let Some(mac) = cur.child_by_field_name("macro")
            && mac.utf8_text(source).is_ok_and(is_ctl_doc_leaf)
        {
            return true;
        }
        if cur.kind() == "token_tree"
            && let Some(bang) = cur.prev_sibling()
            && bang.utf8_text(source).ok() == Some("!")
            && let Some(ident) = bang.prev_sibling()
            && ident.kind() == "identifier"
            && ident.utf8_text(source).is_ok_and(is_ctl_doc_leaf)
        {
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
            if let Ok(text) = node.utf8_text(source) {
                if is_cfg_test_attribute(text) {
                    return true;
                }
                if item.kind() == "function_item" && is_test_fn_attribute(text) {
                    return true;
                }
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
    if direct {
        return true;
    }
    if let Some(inner) = strip_call(expr, "all") {
        return split_top_level_args(inner)
            .into_iter()
            .any(|part| cfg_expr_requires(part, target));
    }
    if let Some(inner) = strip_call(expr, "any") {
        let parts = split_top_level_args(inner);
        return !parts.is_empty()
            && parts
                .into_iter()
                .all(|part| cfg_expr_requires(part, target));
    }
    false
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
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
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

fn is_test_file_path(path: &str) -> bool {
    path == "tests.rs"
        || path.ends_with("/tests.rs")
        || path.starts_with("tests/")
        || path.contains("/tests/")
        || path.starts_with("benches/")
        || path.contains("/benches/")
        || path.starts_with("examples/")
        || path.contains("/examples/")
}
