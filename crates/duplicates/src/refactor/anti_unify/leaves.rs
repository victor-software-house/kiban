//! Leaf-token scanning and free-input checks for helper extraction.

use std::collections::BTreeSet;

use kiban_syntax::{Node, lang::Language};

pub(in crate::refactor) struct TokenLeaf {
    pub(in crate::refactor) node_name: &'static str,
    pub(in crate::refactor) text: String,
    pub(in crate::refactor) byte_start: usize,
    pub(in crate::refactor) byte_end: usize,
}

fn is_string_literal_node(node_name: &str) -> bool {
    matches!(
        node_name,
        "string_literal"
            | "raw_string_literal"
            | "string"
            | "template_string"
            | "interpreted_string_literal"
    )
}

fn has_template_substitution(node: Node<'_>) -> bool {
    let mut child_cursor = node.walk();
    node.named_children(&mut child_cursor)
        .any(|child| child.kind() == "template_substitution")
}

pub(super) fn collect_range_leaves(
    lang: Language,
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> Vec<TokenLeaf> {
    let mut leaves = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let atomic_literal = is_string_literal_node(node.kind())
            && (node.kind() != "template_string" || !has_template_substitution(node));
        if (node.child_count() == 0 || atomic_literal)
            && !node.is_extra()
            && node.start_byte() >= range_start
            && node.end_byte() <= range_end
            && let Some(text) = source
                .get(node.start_byte()..node.end_byte())
                .and_then(|b| str::from_utf8(b).ok())
        {
            leaves.push(TokenLeaf {
                node_name: lang.node_kind_name(node.kind_id()).unwrap_or(""),
                text: text.to_owned(),
                byte_start: node.start_byte().saturating_sub(range_start),
                byte_end: node.end_byte().saturating_sub(range_start),
            });
            if atomic_literal {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return leaves;
                    }
                }
                continue;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return leaves;
            }
        }
    }
}

pub(super) fn collect_multiline_literal_spans(
    root: Node<'_>,
    source: &[u8],
    range_start: usize,
    range_end: usize,
) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if is_string_literal_node(node.kind())
            && node.start_byte() >= range_start
            && node.end_byte() <= range_end
            && source
                .get(node.start_byte()..node.end_byte())
                .is_some_and(|bytes| bytes.contains(&b'\n'))
        {
            spans.push((
                node.start_byte().saturating_sub(range_start),
                node.end_byte().saturating_sub(range_start),
            ));
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return spans;
                }
            }
            continue;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return spans;
            }
        }
    }
}

pub(super) fn is_parameterizable_at(stream: &[TokenLeaf], pos: usize) -> bool {
    stream.get(pos).is_some_and(|tok| {
        matches!(
            tok.node_name,
            "string_content"
                | "string_literal"
                | "raw_string_literal"
                | "string"
                | "template_string"
                | "interpreted_string_literal"
                | "integer_literal"
                | "float_literal"
                | "number"
        ) || (tok.node_name == "identifier" && is_value_ident_at(stream, pos))
    })
}

pub(super) fn is_value_ident_at(stream: &[TokenLeaf], pos: usize) -> bool {
    let prev = pos
        .checked_sub(1)
        .and_then(|i| stream.get(i))
        .map(|t| t.text.as_str());
    let prev2 = pos
        .checked_sub(2)
        .and_then(|i| stream.get(i))
        .map(|t| t.text.as_str());
    let next = stream.get(pos + 1).map(|t| t.text.as_str());
    let mut_borrow = prev == Some("mut") && prev2 == Some("&");
    let blocked_prev = matches!(
        prev,
        Some("." | "::" | "let" | "mut" | "const" | "var" | "local" | "fn")
    ) && !mut_borrow;
    !blocked_prev && !matches!(next, Some("(" | "!" | "::" | ":"))
}

pub(super) fn infer_divergence_annotation(
    lang: Language,
    leaf_streams: &[Vec<TokenLeaf>],
    pos: usize,
) -> Option<String> {
    let first_kind = leaf_streams.first()?.get(pos)?.node_name;
    let all_same_kind = leaf_streams
        .iter()
        .all(|s| s.get(pos).is_some_and(|t| t.node_name == first_kind));
    if !all_same_kind {
        return None;
    }
    match lang {
        Language::Rust => match first_kind {
            "string_literal" | "raw_string_literal" => Some("&str".to_owned()),
            _ => None,
        },
        Language::Go => match first_kind {
            "interpreted_string_literal" | "raw_string_literal" => Some("string".to_owned()),
            _ => None,
        },
        Language::TypeScript | Language::Tsx | Language::Luau => Some(String::new()),
        Language::Python
        | Language::Swift
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => None,
    }
}

pub(super) fn collect_free_inputs(
    leaf_streams: &[Vec<TokenLeaf>],
    declared_per_site: &[BTreeSet<String>],
    param_positions: &BTreeSet<usize>,
) -> Vec<String> {
    let Some(base) = leaf_streams.first() else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (pos, tok) in base.iter().enumerate() {
        if param_positions.contains(&pos)
            || tok.node_name != "identifier"
            || !is_value_ident_at(base, pos)
            || is_builtin_ident(&tok.text)
        {
            continue;
        }
        let shared_free = leaf_streams.iter().enumerate().all(|(idx, stream)| {
            let undeclared = declared_per_site
                .get(idx)
                .is_none_or(|set| !set.contains(&tok.text));
            undeclared && stream.get(pos).is_some_and(|other| other.text == tok.text)
        });
        if shared_free && seen.insert(tok.text.clone()) {
            out.push(tok.text.clone());
        }
    }
    out
}

fn is_builtin_ident(name: &str) -> bool {
    matches!(
        name,
        "_" | "true"
            | "false"
            | "self"
            | "Self"
            | "None"
            | "Some"
            | "Ok"
            | "Err"
            | "nil"
            | "null"
            | "undefined"
            | "this"
    )
}

pub(super) fn mentions_ident(text: &str, ident: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|tok| tok == ident)
}

pub(super) fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
