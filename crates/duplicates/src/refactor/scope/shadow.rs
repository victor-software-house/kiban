//! Header-binding shadow checks for Rust and Go blocks.

use std::collections::BTreeSet;

use kiban_syntax::{Node, lang::Language};

use super::bindings::{EnclosingScope, collect_pattern_idents};

pub(super) fn shadow_enclosing_header_bindings(
    lang: Language,
    node: Node<'_>,
    bytes: &[u8],
    before_byte: usize,
    scope: &mut EnclosingScope,
) {
    match lang {
        Language::Rust => shadow_rust_header_bindings(node, bytes, before_byte, scope),
        Language::Go => shadow_go_header_bindings(node, bytes, before_byte, scope),
        Language::TypeScript
        | Language::Tsx
        | Language::Luau
        | Language::Swift
        | Language::Python
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => {}
    }
}

fn shadow_rust_header_bindings(
    node: Node<'_>,
    bytes: &[u8],
    before_byte: usize,
    scope: &mut EnclosingScope,
) {
    match node.kind() {
        "for_expression" => {
            if node
                .child_by_field_name("body")
                .is_some_and(|body| before_byte >= body.start_byte())
                && let Some(pat) = node.child_by_field_name("pattern")
            {
                clear_pattern_bindings(pat, bytes, scope);
            }
        }
        "if_expression" => {
            if node.child_by_field_name("consequence").is_some_and(|body| {
                before_byte >= body.start_byte() && before_byte < body.end_byte()
            }) && let Some(cond) = node.child_by_field_name("condition")
            {
                clear_let_condition_patterns(cond, bytes, scope);
            }
        }
        "while_expression" => {
            if node
                .child_by_field_name("body")
                .is_some_and(|body| before_byte >= body.start_byte())
                && let Some(cond) = node.child_by_field_name("condition")
            {
                clear_let_condition_patterns(cond, bytes, scope);
            }
        }
        "match_arm" => {
            if node
                .child_by_field_name("value")
                .is_some_and(|val| before_byte >= val.start_byte())
                && let Some(pat) = node.child_by_field_name("pattern")
            {
                let binding_pat =
                    if pat.kind() == "match_pattern" { pat.child(0).unwrap_or(pat) } else { pat };
                clear_pattern_bindings(binding_pat, bytes, scope);
                if let Some(cond) = pat.child_by_field_name("condition") {
                    clear_let_condition_patterns(cond, bytes, scope);
                }
            }
        }
        "closure_expression" => {
            if node
                .child_by_field_name("body")
                .is_some_and(|body| before_byte >= body.start_byte())
                && let Some(params) = node.child_by_field_name("parameters")
            {
                clear_pattern_bindings(params, bytes, scope);
            }
        }
        _ => {}
    }
}

fn shadow_go_header_bindings(
    node: Node<'_>,
    bytes: &[u8],
    before_byte: usize,
    scope: &mut EnclosingScope,
) {
    match node.kind() {
        "if_statement" => {
            if let Some(init) = node.child_by_field_name("initializer")
                && init.kind() == "short_var_declaration"
                && before_byte >= init.end_byte()
                && let Some(left) = init.child_by_field_name("left")
            {
                clear_pattern_bindings(left, bytes, scope);
            }
        }
        "for_statement"
            if node
                .child_by_field_name("body")
                .is_some_and(|body| before_byte >= body.start_byte()) =>
        {
            clear_go_for_header_bindings(node, bytes, scope);
        }
        "type_switch_statement" => {
            if let Some(init) = node.child_by_field_name("initializer")
                && init.kind() == "short_var_declaration"
                && before_byte >= init.end_byte()
                && let Some(left) = init.child_by_field_name("left")
            {
                clear_pattern_bindings(left, bytes, scope);
            }
            if let Some(alias) = node.child_by_field_name("alias")
                && node
                    .child_by_field_name("value")
                    .is_some_and(|val| before_byte >= val.end_byte())
            {
                clear_pattern_bindings(alias, bytes, scope);
            }
        }
        "communication_case" => {
            if let Some(comm) = node.child_by_field_name("communication")
                && comm.kind() == "receive_statement"
                && before_byte >= comm.end_byte()
            {
                let mut rc_walk = comm.walk();
                let is_short_decl = comm
                    .children(&mut rc_walk)
                    .any(|tok| !tok.is_named() && tok.utf8_text(bytes).is_ok_and(|t| t == ":="));
                if is_short_decl && let Some(left) = comm.child_by_field_name("left") {
                    clear_pattern_bindings(left, bytes, scope);
                }
            }
        }
        "func_literal"
            if node
                .child_by_field_name("body")
                .is_some_and(|body| before_byte >= body.start_byte()) =>
        {
            if let Some(params) = node.child_by_field_name("parameters") {
                clear_pattern_bindings(params, bytes, scope);
            }
            if let Some(result) = node
                .child_by_field_name("result")
                .filter(|res| res.kind() == "parameter_list")
            {
                clear_pattern_bindings(result, bytes, scope);
            }
        }
        _ => {}
    }
}

fn clear_let_condition_patterns(node: Node<'_>, bytes: &[u8], scope: &mut EnclosingScope) {
    let mut cursor = node.walk();
    loop {
        let cur = cursor.node();
        if cur.kind() == "let_condition"
            && let Some(pat) = cur.child_by_field_name("pattern")
        {
            clear_pattern_bindings(pat, bytes, scope);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == node.id() {
                return;
            }
        }
    }
}

fn clear_go_for_header_bindings(for_node: Node<'_>, bytes: &[u8], scope: &mut EnclosingScope) {
    let mut walk = for_node.walk();
    for child in for_node.named_children(&mut walk) {
        match child.kind() {
            "for_clause" => {
                if let Some(init) = child.child_by_field_name("initializer")
                    && init.kind() == "short_var_declaration"
                    && let Some(left) = init.child_by_field_name("left")
                {
                    clear_pattern_bindings(left, bytes, scope);
                }
            }
            "range_clause" => {
                let mut rc_walk = child.walk();
                let is_short_decl = child
                    .children(&mut rc_walk)
                    .any(|tok| !tok.is_named() && tok.utf8_text(bytes).is_ok_and(|t| t == ":="));
                if is_short_decl && let Some(left) = child.child_by_field_name("left") {
                    clear_pattern_bindings(left, bytes, scope);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn clear_pattern_bindings(pat: Node<'_>, bytes: &[u8], scope: &mut EnclosingScope) {
    let mut names = BTreeSet::new();
    collect_pattern_idents(pat, bytes, &mut names);
    for name in &names {
        scope.annotations.remove(name);
        scope.mutable_bindings.remove(name);
    }
}
