//! Top-level item spans, doc/attr bounds, and name-use scans.

use std::collections::BTreeSet;

use kiban_syntax::{Node, Tree, lang::Language};
use serde::{Deserialize, Serialize};

/// Access level of a top-level item in its source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclVisibility {
    /// Private or module-local item.
    Private,
    /// Scoped access, such as Rust `pub(super)` or `pub(crate)`.
    Restricted,
    /// Public or exported item.
    Public,
}

/// One top-level item that `extract-to-file` can move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopLevelDecl {
    /// Item name (or target type name for an inherent Rust `impl`).
    pub name: String,
    /// Tree-sitter grammar node kind of the item.
    pub syntax_name: String,
    /// True when this item is an inherent Rust `impl` block for `name`.
    pub is_inherent_impl: bool,
    /// Start byte with leading doc comments and attributes.
    pub full_start: usize,
    /// Start byte of the item node after comments and attributes.
    pub decl_start: usize,
    /// End byte of the item node (exclusive).
    pub end_byte: usize,
    /// Start byte of the item name token (for LSP lookups).
    pub name_byte_start: usize,
    /// Access level in the source file.
    pub visibility: DeclVisibility,
}

/// Lists all top-level movable items in `tree` in source order.
#[must_use]
pub fn list_top_level_decls(tree: &Tree, source: &str, lang: Language) -> Vec<TopLevelDecl> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    let children: Vec<Node<'_>> = root.named_children(&mut cursor).collect();
    let mut decls = Vec::new();

    for (idx, &node) in children.iter().enumerate() {
        let Some((name, name_byte_start, visibility, is_inherent_impl)) =
            classify_top_level_node(node, source, lang)
        else {
            continue;
        };
        let full_start = find_attached_start(&children, idx, node.start_byte(), source, lang);
        decls.push(TopLevelDecl {
            name,
            syntax_name: node.kind().to_owned(),
            is_inherent_impl,
            full_start,
            decl_start: node.start_byte(),
            end_byte: node.end_byte(),
            name_byte_start,
            visibility,
        });
    }
    decls
}

/// Returns byte spans of all import lines in `tree`.
/// Scans skip names that appear only inside imports.
#[must_use]
pub(crate) fn import_statement_spans(tree: &Tree, lang: Language) -> Vec<(usize, usize)> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    let mut spans = Vec::new();
    for child in root.named_children(&mut cursor) {
        if is_import_node(child.kind(), lang) {
            spans.push((child.start_byte(), child.end_byte()));
        }
    }
    spans
}

/// Scans `tree` and splits used names into two sets:
/// - `used_by_moved`: names used inside a moved span
/// - `used_by_kept`: names used outside moved spans and import lines
#[must_use]
pub(crate) fn scan_identifier_uses(
    tree: &Tree,
    source: &str,
    moved_spans: &[(usize, usize)],
    import_spans: &[(usize, usize)],
    decl_name_starts: &BTreeSet<usize>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut used_by_moved = BTreeSet::new();
    let mut used_by_kept = BTreeSet::new();
    let mut cursor = tree.walk();

    loop {
        let node = cursor.node();
        let syntax_name = node.kind();

        if is_trivia_or_literal(syntax_name) {
            // Skip comments and string literals completely.
        } else if node.child_count() == 0 && is_ident_leaf(syntax_name) {
            let start = node.start_byte();
            let end = node.end_byte();
            if !in_any_span(start, end, import_spans)
                && !decl_name_starts.contains(&start)
                && let Ok(text) = node.utf8_text(source.as_bytes())
                && !text.is_empty()
            {
                if in_any_span(start, end, moved_spans) {
                    used_by_moved.insert(text.to_owned());
                } else {
                    used_by_kept.insert(text.to_owned());
                }
            }
        }

        if !is_trivia_or_literal(syntax_name) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return (used_by_moved, used_by_kept);
            }
        }
    }
}

fn classify_top_level_node(
    node: Node<'_>,
    source: &str,
    lang: Language,
) -> Option<(String, usize, DeclVisibility, bool)> {
    match lang {
        Language::Rust => classify_rust_decl(node, source),
        Language::TypeScript | Language::Tsx => classify_ts_decl(node, source),
        Language::Go => classify_go_decl(node, source),
        Language::Swift
        | Language::Bash
        | Language::Python
        | Language::Luau
        | Language::Nix
        | Language::Toml
        | Language::Yaml => classify_generic_decl(node, source),
    }
}

fn classify_rust_decl(
    node: Node<'_>,
    source: &str,
) -> Option<(String, usize, DeclVisibility, bool)> {
    let bytes = source.as_bytes();
    match node.kind() {
        "function_item" | "struct_item" | "enum_item" | "trait_item" | "type_item"
        | "const_item" | "static_item" => {
            let name_node = node.child_by_field_name("name")?;
            let name = name_node.utf8_text(bytes).ok()?.trim().to_owned();
            let vis = rust_visibility(node, bytes);
            Some((name, name_node.start_byte(), vis, false))
        }
        "impl_item" => {
            if node.child_by_field_name("trait").is_some() {
                return None;
            }
            let ty_node = node.child_by_field_name("type")?;
            let raw = ty_node.utf8_text(bytes).ok()?.trim();
            let base = raw.split('<').next().unwrap_or(raw).trim().to_owned();
            (!base.is_empty()).then_some((base, ty_node.start_byte(), DeclVisibility::Public, true))
        }
        _ => None,
    }
}

fn rust_visibility(node: Node<'_>, bytes: &[u8]) -> DeclVisibility {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "visibility_modifier" {
            let raw = child.utf8_text(bytes).unwrap_or("").trim();
            return if raw == "pub" { DeclVisibility::Public } else { DeclVisibility::Restricted };
        }
    }
    DeclVisibility::Private
}

fn classify_ts_decl(node: Node<'_>, source: &str) -> Option<(String, usize, DeclVisibility, bool)> {
    let bytes = source.as_bytes();
    if node.kind() == "export_statement" {
        let decl = node.child_by_field_name("declaration")?;
        let (name, name_start) = ts_decl_name(decl, bytes)?;
        return Some((name, name_start, DeclVisibility::Public, false));
    }
    let (name, name_start) = ts_decl_name(node, bytes)?;
    Some((name, name_start, DeclVisibility::Private, false))
}

fn ts_decl_name(node: Node<'_>, bytes: &[u8]) -> Option<(String, usize)> {
    match node.kind() {
        "function_declaration"
        | "class_declaration"
        | "interface_declaration"
        | "type_alias_declaration"
        | "enum_declaration" => {
            let name_node = node.child_by_field_name("name")?;
            let text = name_node.utf8_text(bytes).ok()?.trim().to_owned();
            (!text.is_empty()).then_some((text, name_node.start_byte()))
        }
        "lexical_declaration" | "variable_declaration" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "variable_declarator"
                    && let Some(name_node) = child.child_by_field_name("name")
                    && let Ok(text) = name_node.utf8_text(bytes)
                {
                    let clean = text.trim();
                    if !clean.is_empty() {
                        return Some((clean.to_owned(), name_node.start_byte()));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn classify_go_decl(node: Node<'_>, source: &str) -> Option<(String, usize, DeclVisibility, bool)> {
    let bytes = source.as_bytes();
    if node.kind() == "method_declaration" {
        let name_node = node.child_by_field_name("name")?;
        let method_name = name_node.utf8_text(bytes).ok()?.trim();
        let recv_type = go_receiver_type_name(node, bytes)?;
        let vis = go_visibility(method_name);
        return Some((
            format!("{recv_type}.{method_name}"),
            name_node.start_byte(),
            vis,
            false,
        ));
    }
    let name_node = match node.kind() {
        "function_declaration" => node.child_by_field_name("name")?,
        "type_declaration" => first_named_child_by_syntax(node, "type_spec")
            .and_then(|spec| spec.child_by_field_name("name"))?,
        "const_declaration" => first_named_child_by_syntax(node, "const_spec")
            .and_then(|spec| spec.child_by_field_name("name"))?,
        "var_declaration" => first_named_child_by_syntax(node, "var_spec")
            .and_then(|spec| spec.child_by_field_name("name"))?,
        _ => return None,
    };
    let name = name_node.utf8_text(bytes).ok()?.trim().to_owned();
    let vis = go_visibility(&name);
    Some((name, name_node.start_byte(), vis, false))
}

fn go_visibility(ident: &str) -> DeclVisibility {
    if ident.chars().next().is_some_and(char::is_uppercase) {
        DeclVisibility::Public
    } else {
        DeclVisibility::Private
    }
}

fn go_receiver_type_name(method_node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let receiver = method_node.child_by_field_name("receiver")?;
    let param = first_named_child_by_syntax(receiver, "parameter_declaration")?;
    let ty_node = param.child_by_field_name("type")?;
    let raw = ty_node.utf8_text(bytes).ok()?.trim();
    let stripped = raw
        .trim_start_matches(|ch: char| ch == '*' || ch == '(' || ch.is_whitespace())
        .trim_end_matches(|ch: char| ch == ')' || ch.is_whitespace());
    let base = stripped
        .split('[')
        .next()
        .unwrap_or(stripped)
        .trim_end_matches(')')
        .trim();
    (!base.is_empty()).then(|| base.to_owned())
}

fn classify_generic_decl(
    node: Node<'_>,
    source: &str,
) -> Option<(String, usize, DeclVisibility, bool)> {
    let bytes = source.as_bytes();
    let name_node = node.child_by_field_name("name")?;
    let name = name_node.utf8_text(bytes).ok()?.trim().to_owned();
    (!name.is_empty()).then_some((name, name_node.start_byte(), DeclVisibility::Public, false))
}

fn first_named_child_by_syntax<'a>(node: Node<'a>, target_syntax: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind() == target_syntax)
}

fn find_attached_start(
    siblings: &[Node<'_>],
    decl_idx: usize,
    decl_start: usize,
    source: &str,
    lang: Language,
) -> usize {
    let mut start = decl_start;
    let mut prev_idx = decl_idx;

    while prev_idx > 0 {
        prev_idx -= 1;
        let Some(&prev) = siblings.get(prev_idx) else {
            break;
        };
        if !is_attachable_trivia(prev, source, lang) {
            break;
        }
        let gap = source.get(prev.end_byte()..start).unwrap_or("");
        if has_blank_line(gap) {
            break;
        }
        start = prev.start_byte();
    }
    start
}

fn is_attachable_trivia(node: Node<'_>, source: &str, lang: Language) -> bool {
    let syntax_name = node.kind();
    let text = node.utf8_text(source.as_bytes()).unwrap_or("").trim();
    match lang {
        Language::Rust => {
            syntax_name == "attribute_item"
                || ((syntax_name == "line_comment" || syntax_name == "block_comment")
                    && !text.starts_with("//!")
                    && !text.starts_with("/*!"))
        }
        Language::Go => {
            syntax_name == "comment"
                && !text.starts_with("//go:build")
                && !text.starts_with("// +build")
                && !text.starts_with("//+build")
        }
        Language::TypeScript | Language::Tsx => syntax_name == "comment",
        Language::Swift
        | Language::Bash
        | Language::Python
        | Language::Luau
        | Language::Nix
        | Language::Toml
        | Language::Yaml => matches!(syntax_name, "comment" | "line_comment" | "block_comment"),
    }
}

fn has_blank_line(gap: &str) -> bool {
    gap.bytes().filter(|&b| b == b'\n').count() >= 2
}

fn is_import_node(syntax_name: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(syntax_name, "use_declaration" | "extern_crate_declaration"),
        Language::TypeScript | Language::Tsx => syntax_name == "import_statement",
        Language::Go => syntax_name == "import_declaration",
        Language::Swift
        | Language::Bash
        | Language::Python
        | Language::Luau
        | Language::Nix
        | Language::Toml
        | Language::Yaml => matches!(
            syntax_name,
            "import_declaration" | "import_statement" | "import_from_statement"
        ),
    }
}

fn is_trivia_or_literal(syntax_name: &str) -> bool {
    matches!(
        syntax_name,
        "comment"
            | "line_comment"
            | "block_comment"
            | "multiline_comment"
            | "string_literal"
            | "raw_string_literal"
            | "string"
            | "string_fragment"
            | "interpreted_string_literal"
            | "raw_string_literal_content"
    )
}

fn is_ident_leaf(syntax_name: &str) -> bool {
    matches!(
        syntax_name,
        "identifier"
            | "type_identifier"
            | "field_identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
            | "package_identifier"
            | "simple_identifier"
    )
}

fn in_any_span(start: usize, end: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| start >= s && end <= e)
}
