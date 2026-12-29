//! Syntax predicates and shape helpers for Scope-Partitioned Parameterized
//! Syntax Tree (SPST) walks.

use kiban_core::plan::ShapeTraits;
use kiban_syntax::{Node, lang::Language};

/// Hashes the depth-2 node shape for Tier-3 baselines.
#[must_use]
pub fn compute_ast_shape(node: Node<'_>) -> u64 {
    let root_traits = node_shape_traits(node.kind());
    let mut children = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        children.push(node_shape_traits(child.kind()));
    }
    ShapeTraits::depth2_hash(root_traits, &children)
}

/// Returns `true` when `kind` is a class, struct, or trait body that skips
/// sibling windows.
#[must_use]
pub fn is_class_member_container(kind: &str) -> bool {
    matches!(
        kind,
        "declaration_list"
            | "field_declaration_list"
            | "class_body"
            | "interface_body"
            | "struct_body"
            | "protocol_body"
            | "enum_variant_list"
    )
}

/// Returns `true` when `node` is a class, struct, or trait body (including
/// Python `class_definition` blocks) that skips sibling windows.
#[must_use]
pub fn is_class_member_container_node(node: Node<'_>) -> bool {
    is_class_member_container(node.kind())
        || (node.kind() == "block"
            && node
                .parent()
                .is_some_and(|parent| parent.kind() == "class_definition"))
}

/// Returns `true` for bodyless Rust `mod foo;` declarations and TypeScript
/// re-export `export ... from "...";` barrel statements.
#[must_use]
pub fn is_structural_barrel_node(node: Node<'_>, lang: Option<Language>) -> bool {
    match node.kind() {
        "mod_item" if matches!(lang, Some(Language::Rust) | None) => {
            node.child_by_field_name("body").is_none()
        }
        "export_statement" if matches!(lang, Some(Language::TypeScript | Language::Tsx) | None) => {
            node.child_by_field_name("source").is_some()
        }
        _ => false,
    }
}

/// Returns `true` when `node` has a public or export marker.
#[must_use]
pub fn is_exported_node(node: Node<'_>, source: &[u8]) -> bool {
    let text = node_bytes(node, source);
    let prefix = str::from_utf8(text.get(..text.len().min(64)).unwrap_or(&[])).unwrap_or("");
    let has_keyword = ["pub ", "pub(", "public ", "open ", "export "]
        .iter()
        .any(|kw| prefix.starts_with(kw));
    has_keyword
        || node
            .parent()
            .is_some_and(|parent| parent.kind() == "export_statement")
        || (matches!(node.kind(), "function_declaration" | "method_declaration")
            && enclosing_decl_name(node, source)
                .and_then(|name| name.first())
                .is_some_and(u8::is_ascii_uppercase))
}

/// Returns the name of the outer func, method, or type node.
#[must_use]
pub fn enclosing_decl_name<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a [u8]> {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if matches!(
            n.kind(),
            "function_item"
                | "function_declaration"
                | "method_definition"
                | "method_declaration"
                | "function_definition"
                | "local_function_declaration"
                | "struct_item"
                | "class_declaration"
                | "class_definition"
                | "impl_item"
        ) {
            if let Some(name_node) = n
                .child_by_field_name("name")
                .or_else(|| n.child_by_field_name("type"))
            {
                let raw = node_bytes(name_node, source);
                if !raw.is_empty() {
                    return Some(raw);
                }
            }
            let mut cursor = n.walk();
            for child in n.named_children(&mut cursor) {
                if matches!(
                    child.kind(),
                    "identifier" | "simple_identifier" | "type_identifier"
                ) {
                    let raw = node_bytes(child, source);
                    if !raw.is_empty() {
                        return Some(raw);
                    }
                }
            }
        }
        cur = n.parent();
    }
    None
}

fn node_shape_traits(kind: &str) -> ShapeTraits {
    let mut bits = 0u8;
    if matches!(
        kind,
        "block" | "statement_block" | "function_body" | "compound_statement"
    ) {
        bits |= ShapeTraits::CODE_BLOCK;
    }
    if matches!(
        kind,
        "array_expression"
            | "array"
            | "object"
            | "dictionary_literal"
            | "array_literal"
            | "table_constructor"
            | "attrset_expression"
            | "list_expression"
            | "list"
            | "dictionary"
            | "set"
    ) {
        bits |= ShapeTraits::COLLECTION_LITERAL;
    }
    if matches!(
        kind,
        "match_arm"
            | "switch_case"
            | "switch_entry"
            | "expression_case"
            | "type_case"
            | "case_item"
            | "case_clause"
    ) {
        bits |= ShapeTraits::CASE_BRANCH;
    }
    if matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "trait_item"
            | "class_declaration"
            | "class_definition"
            | "interface_declaration"
            | "protocol_declaration"
            | "type_spec"
    ) {
        bits |= ShapeTraits::TYPE_DECL;
    }
    if matches!(
        kind,
        "function_item"
            | "function_declaration"
            | "method_definition"
            | "method_declaration"
            | "function_definition"
            | "local_function_declaration"
            | "init_declaration"
    ) {
        bits |= ShapeTraits::FUNC_DECL;
    }
    ShapeTraits::from_bits(bits)
}

pub(super) fn extract_binary_parts(node: Node<'_>) -> Option<(Node<'_>, Node<'_>, Node<'_>)> {
    if let (Some(l), Some(op), Some(r)) = (
        node.child_by_field_name("left"),
        node.child_by_field_name("operator"),
        node.child_by_field_name("right"),
    ) {
        Some((l, op, r))
    } else if node.child_count() == 3 {
        Some((node.child(0)?, node.child(1)?, node.child(2)?))
    } else {
        None
    }
}

pub(super) fn is_binary_expr_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "binary_expression"
            | "binary_operator"
            | "boolean_operator"
            | "comparison_operator"
            | "comparison_expression"
            | "equality_expression"
            | "additive_expression"
            | "multiplicative_expression"
            | "conjunction_expression"
            | "disjunction_expression"
            | "bitwise_operation"
            | "infix_expression"
    )
}

pub(super) fn is_type_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "type_identifier" | "primitive_type" | "predefined_type" | "user_type"
    )
}

pub(super) fn is_label_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "loop_label" | "lifetime" | "statement_identifier" | "label_name"
    )
}

pub(super) fn is_member_syntax(node: Node<'_>, kind: &str) -> bool {
    matches!(kind, "field_identifier" | "property_identifier")
        || node.parent().is_some_and(|parent| {
            matches!(
                parent.kind(),
                "field_expression"
                    | "member_expression"
                    | "selector_expression"
                    | "navigation_suffix"
                    | "attribute"
            ) && parent
                .child_by_field_name("field")
                .or_else(|| parent.child_by_field_name("property"))
                .or_else(|| parent.child_by_field_name("attribute"))
                .is_some_and(|field| field.id() == node.id())
        })
}

fn is_indirect_call_target(parent: Node<'_>) -> bool {
    parent.parent().is_some_and(|grand| {
        matches!(grand.kind(), "call_expression" | "function_call" | "call")
            && grand
                .child_by_field_name("function")
                .or_else(|| grand.child(0))
                .is_some_and(|func| func.id() == parent.id())
    })
}

pub(super) fn is_callee_position(node: Node<'_>) -> bool {
    node.parent().is_some_and(|parent| match parent.kind() {
        "call_expression" | "function_call" | "call" | "command_name" => parent
            .child_by_field_name("function")
            .or_else(|| parent.child(0))
            .is_some_and(|func| func.id() == node.id()),
        "field_expression" | "member_expression" | "selector_expression" | "attribute" => {
            parent
                .child_by_field_name("field")
                .or_else(|| parent.child_by_field_name("property"))
                .or_else(|| parent.child_by_field_name("attribute"))
                .is_some_and(|field| field.id() == node.id())
                && is_indirect_call_target(parent)
        }
        "scoped_identifier" => is_indirect_call_target(parent),
        _ => false,
    })
}

pub(super) fn is_decl_name_position(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    parent
        .child_by_field_name("name")
        .is_some_and(|name| name.id() == node.id())
}

pub(super) fn is_delimiter_bytes(raw: &[u8]) -> bool {
    matches!(
        raw,
        b"(" | b")" | b"{" | b"}" | b"[" | b"]" | b"," | b";" | b"." | b":" | b"->" | b"=>" | b"::"
    )
}

pub(super) fn is_swift_zero_weight(kind: &str) -> bool {
    matches!(kind, "in" | "\\(" | "interpolated_expression")
}

pub(super) fn is_swift_bodyless_property(node: Node<'_>) -> bool {
    let valid_prop = match node.kind() {
        "protocol_property_declaration" => true,
        "property_declaration" => node
            .parent()
            .is_some_and(|parent| matches!(parent.kind(), "class_body" | "protocol_body")),
        _ => false,
    };
    if !valid_prop {
        return false;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            child.kind(),
            "computed_property"
                | "computed_getter"
                | "computed_setter"
                | "willset_didset_block"
                | "statements"
        ) {
            return false;
        }
    }
    true
}

pub(super) fn is_constructor_node(node: Node<'_>, source: &[u8]) -> bool {
    match node.kind() {
        "init_declaration" => true,
        "method_definition" | "function_item" | "function_declaration" | "function_definition" => {
            node.child_by_field_name("name").is_some_and(|name| {
                matches!(
                    node_bytes(name, source),
                    b"constructor" | b"__init__" | b"new"
                )
            })
        }
        _ => false,
    }
}

pub(super) fn is_docstring_node(node: Node<'_>, source: &[u8]) -> bool {
    match node.kind() {
        "line_comment" | "block_comment" => {
            let raw = node_bytes(node, source);
            raw.starts_with(b"///") || raw.starts_with(b"//!") || raw.starts_with(b"/**")
        }
        "expression_statement" => {
            node.named_child_count() == 1
                && node
                    .named_child(0)
                    .is_some_and(|child| child.kind() == "string")
                && node.prev_named_sibling().is_none()
                && node
                    .parent()
                    .is_some_and(|parent| matches!(parent.kind(), "block" | "module"))
        }
        _ => false,
    }
}

pub(super) fn node_bytes<'a>(node: Node<'_>, source: &'a [u8]) -> &'a [u8] {
    source
        .get(node.start_byte()..node.end_byte())
        .unwrap_or(&[])
}
