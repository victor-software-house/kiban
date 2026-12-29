//! Walks enclosing params, locals, and nested shadows for scope types.

use std::collections::{BTreeMap, BTreeSet};

use kiban_syntax::{Node, Parser, lang::Language};

use super::is_concrete_rust_annotation;
use crate::refactor::mutation::has_mutable_specifier;

pub(super) struct EnclosingScope {
    pub(super) annotations: BTreeMap<String, String>,
    pub(super) mutable_bindings: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenericContext {
    Concrete,
    Generic,
}

pub(super) fn find_enclosing_fn(mut cursor: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(node) = cursor {
        if matches!(
            node.kind(),
            "function_item" | "function_declaration" | "method_declaration"
        ) {
            return Some(node);
        }
        cursor = node.parent();
    }
    None
}

pub(super) fn extract_enclosing_scope(
    parser: &mut Parser,
    lang: Language,
    source: &str,
    byte_start: usize,
    byte_end: usize,
) -> EnclosingScope {
    let mut scope = EnclosingScope {
        annotations: BTreeMap::new(),
        mutable_bindings: BTreeSet::new(),
    };
    if let Some(tree) = parser.parse(source, None)
        && let Some(fn_node) = find_enclosing_fn(
            tree.root_node()
                .descendant_for_byte_range(byte_start, byte_end),
        )
    {
        let generics = if has_generic_context(fn_node) {
            GenericContext::Generic
        } else {
            GenericContext::Concrete
        };
        let bytes = source.as_bytes();
        if let Some(params) = fn_node.child_by_field_name("parameters") {
            collect_enclosing_params(lang, params, bytes, generics, &mut scope);
        }
        if let Some(body) = fn_node.child_by_field_name("body") {
            collect_preceding_locals(lang, body, bytes, byte_start, generics, &mut scope);
        }
    }
    scope
}

fn collect_enclosing_params(
    lang: Language,
    params: Node<'_>,
    bytes: &[u8],
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    let mut walk = params.walk();
    for child in params.children(&mut walk) {
        match lang {
            Language::Rust if child.kind() == "parameter" => {
                if generics == GenericContext::Concrete
                    && let (Some(pat), Some(ty)) = (
                        child.child_by_field_name("pattern"),
                        child.child_by_field_name("type"),
                    )
                    && let (Ok(name), Ok(ty_text)) = (pat.utf8_text(bytes), ty.utf8_text(bytes))
                {
                    let ty_trimmed = ty_text.trim();
                    let trimmed = name.trim();
                    let is_mut = trimmed.starts_with("mut ")
                        || has_mutable_specifier(child)
                        || pat.kind() == "mut_pattern";
                    let clean_name = trimmed.strip_prefix("mut ").unwrap_or(trimmed);
                    if is_mut {
                        scope.mutable_bindings.insert(clean_name.to_owned());
                    }
                    if is_concrete_rust_annotation(ty_trimmed) {
                        scope
                            .annotations
                            .insert(clean_name.to_owned(), ty_trimmed.to_owned());
                    }
                }
            }
            Language::Go if child.kind() == "parameter_declaration" => {
                if generics == GenericContext::Concrete
                    && let Some(ty_node) = child.child_by_field_name("type")
                    && let Ok(ty_text) = ty_node.utf8_text(bytes)
                {
                    let ty_trimmed = ty_text.trim();
                    let mut fc = child.walk();
                    for name_node in child.children_by_field_name("name", &mut fc) {
                        if let Ok(name) = name_node.utf8_text(bytes) {
                            let clean = name.trim();
                            if !clean.is_empty() && clean != "_" {
                                scope
                                    .annotations
                                    .insert(clean.to_owned(), ty_trimmed.to_owned());
                            }
                        }
                    }
                }
            }
            Language::Rust
            | Language::Go
            | Language::TypeScript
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
}

fn collect_preceding_locals(
    lang: Language,
    container: Node<'_>,
    bytes: &[u8],
    before_byte: usize,
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    let mut cursor = container.walk();
    for stmt in container.named_children(&mut cursor) {
        if stmt.start_byte() >= before_byte {
            break;
        }
        if stmt.end_byte() > before_byte {
            shadow_enclosing_header_bindings(lang, stmt, bytes, before_byte, scope);
            collect_preceding_locals(lang, stmt, bytes, before_byte, generics, scope);
            break;
        }
        apply_preceding_stmt(lang, stmt, bytes, before_byte, generics, scope);
    }
}

fn apply_preceding_stmt(
    lang: Language,
    stmt: Node<'_>,
    bytes: &[u8],
    before_byte: usize,
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    match (lang, stmt.kind()) {
        (Language::Rust, "let_declaration") => {
            let pattern = stmt.child_by_field_name("pattern");
            if let Some(pat) = pattern {
                clear_pattern_bindings(pat, bytes, scope);
            }
            if let Some(pat) = pattern
                && let Some(name) = simple_rust_binding_name(pat, bytes)
            {
                if pat.kind() == "mut_pattern" || has_mutable_specifier(stmt) {
                    scope.mutable_bindings.insert(name.clone());
                }
                if generics == GenericContext::Concrete
                    && let Some(ty) = stmt
                        .child_by_field_name("type")
                        .and_then(|t| t.utf8_text(bytes).ok())
                        .map(str::trim)
                        .filter(|t| is_concrete_rust_annotation(t))
                {
                    scope.annotations.insert(name, ty.to_owned());
                }
            }
        }
        (Language::Go, "statement_list") => {
            collect_preceding_locals(lang, stmt, bytes, before_byte, generics, scope);
        }
        (Language::Go, "var_declaration") => {
            collect_go_var_declaration(stmt, bytes, generics, scope);
        }
        (Language::Go, "short_var_declaration") => {
            if let Some(left) = stmt.child_by_field_name("left") {
                clear_pattern_bindings(left, bytes, scope);
            }
        }
        _ => {}
    }
}

fn shadow_enclosing_header_bindings(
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

fn clear_pattern_bindings(pat: Node<'_>, bytes: &[u8], scope: &mut EnclosingScope) {
    let mut names = BTreeSet::new();
    collect_pattern_idents(pat, bytes, &mut names);
    for name in &names {
        scope.annotations.remove(name);
        scope.mutable_bindings.remove(name);
    }
}

fn collect_go_var_declaration(
    stmt: Node<'_>,
    bytes: &[u8],
    generics: GenericContext,
    scope: &mut EnclosingScope,
) {
    let mut outer = stmt.walk();
    let container = stmt
        .named_children(&mut outer)
        .find(|child| child.kind() == "var_spec_list")
        .unwrap_or(stmt);
    let mut walk = container.walk();
    for spec in container.named_children(&mut walk) {
        if spec.kind() != "var_spec" {
            continue;
        }
        let ty = (generics == GenericContext::Concrete)
            .then(|| {
                spec.child_by_field_name("type")
                    .and_then(|t| t.utf8_text(bytes).ok())
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
            })
            .flatten();
        let mut fc = spec.walk();
        for name_node in spec.children_by_field_name("name", &mut fc) {
            if let Ok(raw) = name_node.utf8_text(bytes) {
                let clean = raw.trim();
                if !clean.is_empty() && clean != "_" {
                    scope.annotations.remove(clean);
                    if let Some(ty_str) = ty {
                        scope
                            .annotations
                            .insert(clean.to_owned(), ty_str.to_owned());
                    }
                }
            }
        }
    }
}

pub(super) fn has_generic_context(fn_node: Node<'_>) -> bool {
    let fn_is_generic = fn_node.child_by_field_name("type_parameters").is_some()
        || (fn_node.kind() == "method_declaration"
            && fn_node
                .child_by_field_name("receiver")
                .is_some_and(receiver_has_generic_param));
    if fn_is_generic {
        return true;
    }
    let mut cursor = fn_node.parent();
    while let Some(node) = cursor {
        if matches!(node.kind(), "impl_item" | "trait_item")
            && node.child_by_field_name("type_parameters").is_some()
        {
            return true;
        }
        cursor = node.parent();
    }
    false
}

fn receiver_has_generic_param(root: Node<'_>) -> bool {
    let mut cursor = root.walk();
    loop {
        if cursor.node().kind() == "generic_type" {
            return true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() || cursor.node().id() == root.id() {
                return false;
            }
        }
    }
}

pub(in crate::refactor) fn collect_ast_declared_locals(
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.start_byte() >= range_start && node.end_byte() <= range_end {
            match node.kind() {
                "let_declaration" | "for_expression" | "let_condition" | "match_arm" => {
                    if let Some(mut pat) = node.child_by_field_name("pattern") {
                        if pat.kind() == "match_pattern"
                            && let Some(inner) = pat.named_child(0)
                        {
                            pat = inner;
                        }
                        collect_pattern_idents(pat, source, &mut out);
                    }
                }
                "closure_parameters" | "parameters" => {
                    collect_pattern_idents(node, source, &mut out);
                }
                "variable_declarator" | "var_spec" | "parameter_declaration" => {
                    if let Some(name) = node.child_by_field_name("name") {
                        collect_pattern_idents(name, source, &mut out);
                    }
                }
                "short_var_declaration" | "for_in_statement" => {
                    if let Some(left) = node.child_by_field_name("left") {
                        collect_pattern_idents(left, source, &mut out);
                    }
                }
                "range_clause" => {
                    let mut walk = node.walk();
                    let is_short_decl = node.children(&mut walk).any(|child| {
                        !child.is_named() && child.utf8_text(source).is_ok_and(|t| t == ":=")
                    });
                    if is_short_decl && let Some(left) = node.child_by_field_name("left") {
                        collect_pattern_idents(left, source, &mut out);
                    }
                }
                "variable_declaration" => {
                    if let Some(first) = node.named_child(0) {
                        let lhs = if first.kind() == "assignment_statement" {
                            first.named_child(0)
                        } else {
                            Some(first)
                        };
                        if let Some(vars) = lhs {
                            collect_pattern_idents(vars, source, &mut out);
                        }
                    }
                }
                "for_numeric_clause" | "for_generic_clause" => {
                    if let Some(first) = node.named_child(0) {
                        collect_pattern_idents(first, source, &mut out);
                    }
                }
                _ => {}
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

pub(in crate::refactor) fn collect_declared_local_annotations(
    lang: Language,
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !matches!(lang, Language::Rust | Language::Go) {
        return out;
    }
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.start_byte() >= range_start && node.end_byte() <= range_end {
            match (lang, node.kind()) {
                (Language::Rust, "let_declaration") => {
                    if let (Some(pat), Some(ty)) = (
                        node.child_by_field_name("pattern"),
                        node.child_by_field_name("type"),
                    ) && let Some(name) = simple_rust_binding_name(pat, source)
                        && let Ok(ty_text) = ty.utf8_text(source)
                    {
                        let ty_trimmed = ty_text.trim();
                        if is_concrete_rust_annotation(ty_trimmed) {
                            out.insert(name, ty_trimmed.to_owned());
                        }
                    }
                }
                (Language::Go, "var_spec") => {
                    if let Some(ty) = node.child_by_field_name("type")
                        && let Ok(ty_text) = ty.utf8_text(source)
                    {
                        let ty_trimmed = ty_text.trim();
                        if !ty_trimmed.is_empty() {
                            let mut field_cursor = node.walk();
                            for name_node in node.children_by_field_name("name", &mut field_cursor)
                            {
                                if let Ok(name) = name_node.utf8_text(source) {
                                    let clean = name.trim();
                                    if !clean.is_empty() && clean != "_" {
                                        out.insert(clean.to_owned(), ty_trimmed.to_owned());
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn simple_rust_binding_name(pat: Node<'_>, source: &[u8]) -> Option<String> {
    let ident = match pat.kind() {
        "identifier" => Some(pat),
        "mut_pattern" => {
            let mut cursor = pat.walk();
            pat.named_children(&mut cursor)
                .find(|child| child.kind() == "identifier")
        }
        _ => None,
    }?;
    let text = ident.utf8_text(source).ok()?.trim();
    (!text.is_empty() && text != "_").then(|| text.to_owned())
}

fn collect_pattern_idents(node: Node<'_>, source: &[u8], out: &mut BTreeSet<String>) {
    let mut cursor = node.walk();
    loop {
        let cur = cursor.node();
        if cur.child_count() == 0
            && matches!(cur.kind(), "identifier" | "shorthand_field_identifier")
            && let Ok(text) = cur.utf8_text(source)
            && !text.is_empty()
            && text != "_"
        {
            out.insert(text.to_owned());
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
