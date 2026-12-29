//! Finds local names and parameter types from syntax trees.

use std::collections::{BTreeMap, BTreeSet};

use kiban_syntax::{Node, Parser, lang::Language};

use super::anti_unify::CloneSite;

pub(super) fn resolve_free_input_annotations(
    lang: Language,
    sites: &[CloneSite],
    free_inputs: &[String],
) -> Result<Vec<(String, String)>, String> {
    if free_inputs.is_empty() {
        return Ok(Vec::new());
    }
    match lang {
        Language::TypeScript | Language::Tsx | Language::Luau => Ok(free_inputs
            .iter()
            .map(|name| (name.clone(), String::new()))
            .collect()),
        Language::Rust
        | Language::Go
        | Language::Swift
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => {
            let mut parser = init_parser(lang)?;
            let site_param_maps: Vec<_> = sites
                .iter()
                .map(|site| {
                    extract_enclosing_param_annotations(
                        &mut parser,
                        lang,
                        &site.source,
                        site.byte_start,
                        site.byte_end,
                    )
                })
                .collect();
            free_inputs
                .iter()
                .map(|name| resolve_shared_param_annotation(lang, name, &site_param_maps))
                .collect()
        }
    }
}

fn init_parser(lang: Language) -> Result<Parser, String> {
    let mut parser = Parser::new();
    let grammar = lang
        .try_grammar()
        .ok_or_else(|| format!("grammar unavailable for {lang:?}"))?;
    parser
        .set_language(&grammar)
        .map_err(|err| format!("grammar unavailable for {lang:?}: {err}"))?;
    Ok(parser)
}

fn resolve_shared_param_annotation(
    lang: Language,
    name: &str,
    site_param_maps: &[BTreeMap<String, String>],
) -> Result<(String, String), String> {
    let first_ty = site_param_maps
        .first()
        .and_then(|m| m.get(name))
        .ok_or_else(|| {
            format!("cannot prove parameter annotation for free input {name:?} in {lang:?}")
        })?;
    if site_param_maps
        .iter()
        .all(|m| m.get(name) == Some(first_ty))
    {
        Ok((name.to_owned(), first_ty.clone()))
    } else {
        Err(format!(
            "free input {name:?} has differing parameter annotations across sites"
        ))
    }
}

fn find_enclosing_fn(mut cursor: Option<Node<'_>>) -> Option<Node<'_>> {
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

fn extract_enclosing_param_annotations(
    parser: &mut Parser,
    lang: Language,
    source: &str,
    byte_start: usize,
    byte_end: usize,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(tree) = parser.parse(source, None) else {
        return out;
    };
    if let Some((fn_node, params)) = find_enclosing_fn(
        tree.root_node()
            .descendant_for_byte_range(byte_start, byte_end),
    )
    .and_then(|node| Some((node, node.child_by_field_name("parameters")?)))
    {
        let has_enclosing_generics = has_generic_context(fn_node);
        let bytes = source.as_bytes();
        let mut walk = params.walk();
        for child in params.children(&mut walk) {
            match lang {
                Language::Rust if child.kind() == "parameter" => {
                    if !has_enclosing_generics
                        && let (Some(pat), Some(ty)) = (
                            child.child_by_field_name("pattern"),
                            child.child_by_field_name("type"),
                        )
                        && let (Ok(name), Ok(ty_text)) = (pat.utf8_text(bytes), ty.utf8_text(bytes))
                    {
                        let ty_trimmed = ty_text.trim();
                        if is_concrete_rust_annotation(ty_trimmed) {
                            let trimmed = name.trim();
                            let clean_name = trimmed.strip_prefix("mut ").unwrap_or(trimmed);
                            out.insert(clean_name.to_owned(), ty_trimmed.to_owned());
                        }
                    }
                }
                Language::Go if child.kind() == "parameter_declaration" => {
                    if let (Some(name_node), Some(ty_node)) = (
                        child.child_by_field_name("name"),
                        child.child_by_field_name("type"),
                    ) && let (Ok(name), Ok(ty_text)) =
                        (name_node.utf8_text(bytes), ty_node.utf8_text(bytes))
                    {
                        out.insert(name.trim().to_owned(), ty_text.trim().to_owned());
                    }
                }
                Language::Rust
                | Language::Go
                | Language::TypeScript
                | Language::Tsx
                | Language::Luau
                | Language::Swift
                | Language::Nix
                | Language::Bash
                | Language::Toml
                | Language::Yaml => {}
            }
        }
    }
    out
}

fn has_generic_context(fn_node: Node<'_>) -> bool {
    if fn_node.child_by_field_name("type_parameters").is_some() {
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

pub(super) fn collect_ast_declared_locals(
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
                "short_var_declaration" | "range_clause" | "for_in_statement" => {
                    if let Some(left) = node.child_by_field_name("left") {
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

pub(super) fn is_concrete_rust_annotation(ty: &str) -> bool {
    !ty.is_empty()
        && !ty.contains('\'')
        && !ty.contains("impl ")
        && !ty.contains("Self")
        && !ty
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|tok| tok == "_")
}

pub(super) fn collect_declared_local_annotations(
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
            && cur.kind() == "identifier"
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
