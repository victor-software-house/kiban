//! Rust test-scope, dedenting-macro, and inline-snapshot classification.

use tree_sitter::Node;

/// Returns true when `path` or any enclosing item is Rust test code.
#[must_use]
pub fn is_in_rust_test_code(path: &str, node: Node<'_>, source: &[u8]) -> bool {
    if is_test_file_path(path) {
        return true;
    }
    let mut current = Some(node);
    while let Some(cur) = current {
        if matches!(cur.kind(), "mod_item" | "function_item") && has_test_attribute(cur, source) {
            return true;
        }
        current = cur.parent();
    }
    false
}

/// Returns true when `node` sits directly inside an `indoc!`/`dedent!` macro.
#[must_use]
pub fn is_inside_dedent_macro(node: Node<'_>, source: &[u8]) -> bool {
    let Some(token_tree) = node.parent() else {
        return false;
    };
    if token_tree.kind() != "token_tree" {
        return false;
    }
    let Some(mac) = token_tree.parent() else {
        return false;
    };
    if mac.kind() != "macro_invocation" {
        return false;
    }
    let Some(name_node) = mac.child_by_field_name("macro") else {
        return false;
    };
    let Ok(name) = name_node.utf8_text(source) else {
        return false;
    };
    let leaf = name.rsplit("::").next().unwrap_or(name);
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
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                if compact.contains("cfg(test)")
                    || compact == "#[test]"
                    || compact.ends_with("::test]")
                    || compact.contains("::test(")
                {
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
