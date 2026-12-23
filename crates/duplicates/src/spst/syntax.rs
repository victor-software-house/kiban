//! Syntax predicates and shape helpers for Scope-Partitioned Parameterized
//! Syntax Tree (SPST) walks.

use kiban_core::plan::ShapeTraits;
use kiban_syntax::Node;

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

/// Returns `true` when `node` has a public or export marker.
#[must_use]
pub fn is_exported_node(node: Node<'_>, source: &[u8]) -> bool {
    let text = node_bytes(node, source);
    let prefix = str::from_utf8(text.get(..text.len().min(64)).unwrap_or(&[])).unwrap_or("");
    if prefix.starts_with("pub ")
        || prefix.starts_with("pub(")
        || prefix.starts_with("public ")
        || prefix.starts_with("open ")
        || prefix.starts_with("export ")
    {
        return true;
    }
    if let Some(parent) = node.parent()
        && parent.kind() == "export_statement"
    {
        return true;
    }
    if matches!(node.kind(), "function_declaration" | "method_declaration")
        && let Some(name) = enclosing_decl_name(node, source)
    {
        return name.first().is_some_and(u8::is_ascii_uppercase);
    }
    false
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
    ) {
        bits |= ShapeTraits::CASE_BRANCH;
    }
    if matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "trait_item"
            | "class_declaration"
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
        return Some((l, op, r));
    }
    if node.child_count() == 3 {
        return Some((node.child(0)?, node.child(1)?, node.child(2)?));
    }
    None
}

pub(super) fn is_binary_expr_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "binary_expression"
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
    if matches!(kind, "field_identifier" | "property_identifier") {
        return true;
    }
    if let Some(parent) = node.parent()
        && matches!(
            parent.kind(),
            "field_expression" | "member_expression" | "selector_expression" | "navigation_suffix"
        )
        && parent
            .child_by_field_name("field")
            .or_else(|| parent.child_by_field_name("property"))
            .is_some_and(|field| field.id() == node.id())
    {
        return true;
    }
    false
}

pub(super) fn is_callee_position(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    if matches!(
        parent.kind(),
        "call_expression" | "function_call" | "call" | "command_name"
    ) && parent
        .child_by_field_name("function")
        .or_else(|| parent.child(0))
        .is_some_and(|func| func.id() == node.id())
    {
        return true;
    }
    if matches!(
        parent.kind(),
        "field_expression" | "member_expression" | "selector_expression"
    ) && parent
        .child_by_field_name("field")
        .or_else(|| parent.child_by_field_name("property"))
        .is_some_and(|field| field.id() == node.id())
        && let Some(grand) = parent.parent()
        && matches!(grand.kind(), "call_expression" | "function_call" | "call")
        && grand
            .child_by_field_name("function")
            .or_else(|| grand.child(0))
            .is_some_and(|func| func.id() == parent.id())
    {
        return true;
    }
    if parent.kind() == "scoped_identifier"
        && let Some(grand) = parent.parent()
        && matches!(grand.kind(), "call_expression" | "function_call" | "call")
        && grand
            .child_by_field_name("function")
            .or_else(|| grand.child(0))
            .is_some_and(|func| func.id() == parent.id())
    {
        return true;
    }
    false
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
    if !matches!(
        node.kind(),
        "property_declaration" | "protocol_property_declaration"
    ) {
        return false;
    }
    if node.kind() == "property_declaration"
        && !node
            .parent()
            .is_some_and(|parent| matches!(parent.kind(), "class_body" | "protocol_body"))
    {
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
    if node.kind() == "init_declaration" {
        return true;
    }
    if matches!(
        node.kind(),
        "method_definition" | "function_item" | "function_declaration"
    ) && let Some(name) = node.child_by_field_name("name")
    {
        let raw = node_bytes(name, source);
        return matches!(raw, b"constructor" | b"__init__" | b"new");
    }
    false
}

pub(super) fn is_docstring_node(node: Node<'_>, source: &[u8]) -> bool {
    let kind = node.kind();
    if matches!(kind, "line_comment" | "block_comment") {
        let raw = node_bytes(node, source);
        return raw.starts_with(b"///") || raw.starts_with(b"//!") || raw.starts_with(b"/**");
    }
    false
}

pub(super) fn node_bytes<'a>(node: Node<'_>, source: &'a [u8]) -> &'a [u8] {
    source
        .get(node.start_byte()..node.end_byte())
        .unwrap_or(&[])
}
