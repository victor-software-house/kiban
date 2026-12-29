//! Serde buffering rules for `#[derive(Deserialize)]` types.

use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use kiban_syntax::{Node, node_span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BodyScope {
    Enum,
    Struct,
}

pub(super) fn check_serde_buffered_input(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if !has_derive_deserialize(node, source) {
        return;
    }

    if node.kind() == "enum_item" {
        let mut sib = node.prev_sibling();
        while let Some(cur) = sib {
            if cur.kind() == "attribute_item" {
                if let Ok(text) = cur.utf8_text(source)
                    && serde_attr_has_enum_buffering(text)
                {
                    push_serde_diag(path, cur, out);
                }
                sib = cur.prev_sibling();
                continue;
            }
            if matches!(cur.kind(), "line_comment" | "block_comment") {
                sib = cur.prev_sibling();
                continue;
            }
            break;
        }
    }

    if let Some(body) = node.child_by_field_name("body") {
        let scope = if node.kind() == "enum_item" { BodyScope::Enum } else { BodyScope::Struct };
        let mut stack = vec![body];
        while let Some(cur) = stack.pop() {
            if cur.kind() == "attribute_item"
                && let Ok(text) = cur.utf8_text(source)
                && serde_attr_has_body_buffering(text, scope)
            {
                push_serde_diag(path, cur, out);
            }
            let mut cursor = cur.walk();
            for child in cur.children(&mut cursor) {
                stack.push(child);
            }
        }
    }
}

fn push_serde_diag(path: &str, attr_node: Node<'_>, out: &mut Vec<Diagnostic>) {
    out.push(Diagnostic {
        rule_id: "rust/serde-buffered-input".to_owned(),
        path: path.to_owned(),
        span: node_span(attr_node),
        severity: Severity::Error,
        message: "serde Deserialize type uses buffering (untagged, enum tag, or flatten)"
            .to_owned(),
        note: Some("Use an externally tagged enum or a nested struct instead.".to_owned()),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    });
}

fn has_derive_deserialize(item: Node<'_>, source: &[u8]) -> bool {
    let mut sib = item.prev_sibling();
    while let Some(cur) = sib {
        if cur.kind() == "attribute_item" {
            if let Ok(text) = cur.utf8_text(source)
                && let Some(inner) = strip_attr_call(text, "derive")
                && contains_ident(inner, "Deserialize")
            {
                return true;
            }
            sib = cur.prev_sibling();
            continue;
        }
        if matches!(cur.kind(), "line_comment" | "block_comment") {
            sib = cur.prev_sibling();
            continue;
        }
        break;
    }
    false
}

fn serde_attr_has_enum_buffering(attr_text: &str) -> bool {
    let Some(inner) = strip_attr_call(attr_text, "serde") else {
        return false;
    };
    has_unquoted_token(inner, "untagged", TokenMatch::Word)
        || has_unquoted_token(inner, "tag", TokenMatch::Assignment)
}

fn serde_attr_has_body_buffering(attr_text: &str, scope: BodyScope) -> bool {
    strip_attr_call(attr_text, "serde").is_some_and(|inner| {
        has_unquoted_token(inner, "flatten", TokenMatch::Word)
            || (scope == BodyScope::Enum && has_unquoted_token(inner, "untagged", TokenMatch::Word))
    })
}

fn strip_attr_call<'a>(attr_text: &'a str, name: &str) -> Option<&'a str> {
    let body = attr_text
        .trim()
        .strip_prefix("#[")?
        .strip_suffix(']')?
        .trim();
    let rest = body.strip_prefix(name)?.trim();
    rest.strip_prefix('(')?.strip_suffix(')')
}

fn contains_ident(text: &str, target: &str) -> bool {
    text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .any(|word| word == target)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenMatch {
    Word,
    Assignment,
}

fn has_unquoted_token(text: &str, target: &str, mode: TokenMatch) -> bool {
    let mut in_quotes = false;
    let mut escaped = false;
    let mut start: Option<usize> = None;

    for (idx, &byte) in text.as_bytes().iter().enumerate() {
        if in_quotes {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_quotes = false,
                (false, _) => {}
            }
            continue;
        }
        if byte == b'"' {
            if mode == TokenMatch::Word
                && let Some(word_start) = start.take()
                && text.get(word_start..idx) == Some(target)
            {
                return true;
            }
            start = None;
            in_quotes = true;
            continue;
        }
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(word_start) = start.take()
            && text.get(word_start..idx) == Some(target)
            && (mode == TokenMatch::Word
                || text
                    .get(idx..)
                    .is_some_and(|rest| rest.trim_start().starts_with('=')))
        {
            return true;
        }
    }

    mode == TokenMatch::Word
        && start.is_some_and(|word_start| text.get(word_start..) == Some(target))
}
