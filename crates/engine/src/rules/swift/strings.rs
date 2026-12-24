//! Swift string and line-join rules for `@std/swift`.

use kiban_core::diagnostic::{Diagnostic, TextEdit};
use kiban_core::plan::Severity;
use kiban_syntax::{Node, node_span};

use crate::rules::push_error_diag;

pub(super) fn check_long_embedded_text(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    max_lines: usize,
    out: &mut Vec<Diagnostic>,
) {
    let Ok(text) = node.utf8_text(source) else {
        return;
    };
    let newlines = text.bytes().filter(|&b| b == b'\n').count();
    // Multiline """...""" literals include opening/closing delimiter lines.
    if newlines >= max_lines + 2 {
        push_error_diag(
            path,
            node,
            "swift/long-embedded-text",
            &format!("Embedded Swift string literal exceeds {max_lines} lines"),
            "Move long configs, templates, and fixtures into dedicated resource files.",
            out,
        );
    }
}

pub(super) fn check_no_escaped_quote(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Ok(raw) = node.utf8_text(source) else {
        return;
    };
    let Some(body) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return;
    };
    let Some(unescaped) = unescape_quote_only(body) else {
        return;
    };
    let hashes = "#".repeat(max_quote_hash_run(&unescaped) + 1);
    let replacement = format!(r#"{hashes}"{unescaped}"{hashes}"#);
    let span = node_span(node);
    out.push(Diagnostic {
        rule_id: "swift/no-escaped-quote".to_owned(),
        path: path.to_owned(),
        span,
        severity: Severity::Error,
        message: "Double-quoted Swift string escapes quotes instead of using a raw string"
            .to_owned(),
        note: Some(r##"Use an extended string literal such as #"{"key": "value"}"#."##.to_owned()),
        fix: Some(TextEdit {
            byte_start: span.byte_start,
            byte_end: span.byte_end,
            replacement,
        }),
        related: Vec::new(),
    });
}

pub(super) fn check_no_escaped_newline_literal(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Ok(raw) = node.utf8_text(source) else {
        return;
    };
    let Some(body) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return;
    };
    if contains_unescaped_seq(body, b'r') {
        return;
    }
    if has_non_trailing_escaped_newline(body) {
        push_error_diag(
            path,
            node,
            "swift/no-escaped-newline",
            "Multiline Swift string avoids a multiline literal with escaped \\n",
            r#"Write multiline text with Swift indented `"""..."""` literals or resource files."#,
            out,
        );
    }
}

pub(super) fn check_no_escaped_newline_call(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if is_repeating_newline_call(node, source) {
        push_error_diag(
            path,
            node,
            "swift/no-escaped-newline",
            "String(repeating: \"\\n\", count: N) avoids a multiline literal",
            r#"Write multiline text with Swift indented `"""..."""` literals."#,
            out,
        );
        return;
    }

    let Some((target, kind)) = classify_literal_append(node, source) else {
        return;
    };
    let Some(prev) = prev_meaningful_sibling(node) else {
        return;
    };
    let Some((prev_target, prev_kind)) = classify_literal_append(prev, source) else {
        return;
    };
    if target != prev_target {
        return;
    }
    let flagged = matches!(
        (prev_kind, kind),
        (
            LiteralAppend::BareNewline | LiteralAppend::TrailingNewline,
            LiteralAppend::BareNewline
        ) | (
            LiteralAppend::TrailingNewline,
            LiteralAppend::Literal | LiteralAppend::TrailingNewline
        )
    );
    if flagged {
        push_error_diag(
            path,
            node,
            "swift/no-escaped-newline",
            "Consecutive literal newline appends avoid a multiline Swift literal",
            r#"Combine consecutive literal appends into a Swift `"""..."""` literal."#,
            out,
        );
    }
}

pub(super) fn check_no_literal_line_join(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some(nav) = find_child_with_node_name(node, "navigation_expression") else {
        return;
    };
    let Some(suffix) = nav.child_by_field_name("suffix") else {
        return;
    };
    if suffix.utf8_text(source).ok() != Some(".joined") {
        return;
    }
    let Some(call_suffix) = find_child_with_node_name(node, "call_suffix") else {
        return;
    };
    let Ok(args_text) = call_suffix.utf8_text(source) else {
        return;
    };
    if !is_newline_or_empty_joined_args(args_text) {
        return;
    }
    let Some(target) = nav.child_by_field_name("target") else {
        return;
    };

    let matched = match target.kind() {
        "array_literal" => is_literal_string_array(target),
        "simple_identifier" => target
            .utf8_text(source)
            .is_ok_and(|name| has_enclosing_literal_array_let(node, name, source)),
        _ => false,
    };
    if matched {
        push_error_diag(
            path,
            node,
            "swift/no-literal-line-join",
            r#"String literal assembled with .joined() instead of a plain literal or """...""""#,
            r#"Write literal text as one string or a Swift `"""..."""` multiline literal."#,
            out,
        );
    }
}

#[derive(Clone, Copy)]
enum LiteralAppend {
    BareNewline,
    TrailingNewline,
    Literal,
}

fn classify_literal_append<'a>(
    node: Node<'_>,
    source: &'a [u8],
) -> Option<(&'a str, LiteralAppend)> {
    let nav = find_child_with_node_name(node, "navigation_expression")?;
    let suffix = nav.child_by_field_name("suffix")?;
    if suffix.utf8_text(source).ok() != Some(".append") {
        return None;
    }
    let target = nav.child_by_field_name("target")?.utf8_text(source).ok()?;
    let call_suffix = find_child_with_node_name(node, "call_suffix")?;
    let value_args = find_child_with_node_name(call_suffix, "value_arguments")?;
    let mut cursor = value_args.walk();
    let args: Vec<Node<'_>> = value_args
        .named_children(&mut cursor)
        .filter(|n| n.kind() == "value_argument")
        .collect();
    if args.len() != 1 {
        return None;
    }
    let arg = *args.first()?;
    let lit = find_string_descendant(arg)?;
    let raw = lit.utf8_text(source).ok()?;
    if contains_unescaped_seq(raw, b'r') {
        return None;
    }
    if lit.kind() == "line_string_literal" && raw == r#""\n""# {
        return Some((target, LiteralAppend::BareNewline));
    }
    if lit.kind() == "line_string_literal"
        && let Some(body) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        && ends_with_unescaped_newline(body)
    {
        return Some((target, LiteralAppend::TrailingNewline));
    }
    Some((target, LiteralAppend::Literal))
}

fn is_repeating_newline_call(node: Node<'_>, source: &[u8]) -> bool {
    let is_string_ctor = find_child_with_node_name(node, "simple_identifier")
        .and_then(|id| id.utf8_text(source).ok())
        == Some("String");
    if !is_string_ctor {
        return false;
    }
    let Some(call_suffix) = find_child_with_node_name(node, "call_suffix") else {
        return false;
    };
    let Some(value_args) = find_child_with_node_name(call_suffix, "value_arguments") else {
        return false;
    };
    let mut has_repeating_nl = false;
    let mut has_int_count = false;
    let mut cursor = value_args.walk();
    for arg in value_args.named_children(&mut cursor) {
        if arg.kind() != "value_argument" {
            continue;
        }
        let label = arg
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(source).ok());
        let val = arg.child_by_field_name("value");
        match (label, val) {
            (Some("repeating"), Some(v))
                if v.kind() == "line_string_literal"
                    && v.utf8_text(source).ok() == Some(r#""\n""#) =>
            {
                has_repeating_nl = true;
            }
            (Some("count"), Some(v)) if v.kind() == "integer_literal" => {
                has_int_count = true;
            }
            _ => {}
        }
    }
    has_repeating_nl && has_int_count
}

fn is_newline_or_empty_joined_args(args: &str) -> bool {
    let trimmed = args.trim();
    let Some(inner) = trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    let inner = inner.trim();
    if inner.is_empty() {
        return true;
    }
    let Some(after) = inner.strip_prefix("separator:") else {
        return false;
    };
    matches!(after.trim(), r#""""# | r#""\n""#)
}

fn is_literal_string_array(array_node: Node<'_>) -> bool {
    let mut string_count = 0usize;
    let mut cursor = array_node.walk();
    for child in array_node.named_children(&mut cursor) {
        match child.kind() {
            "line_string_literal" | "raw_string_literal" => string_count += 1,
            "comment" | "multiline_comment" => {}
            _ => return false,
        }
    }
    string_count >= 2
}

fn has_enclosing_literal_array_let(node: Node<'_>, name: &str, source: &[u8]) -> bool {
    let mut parent = node.parent();
    while let Some(scope) = parent {
        let mut cursor = scope.walk();
        for child in scope.named_children(&mut cursor) {
            if child.kind() != "property_declaration" {
                continue;
            }
            let is_let = find_child_with_node_name(child, "value_binding_pattern")
                .and_then(|n| n.utf8_text(source).ok())
                == Some("let");
            let bound_name = child
                .child_by_field_name("name")
                .and_then(|pat| pat.child_by_field_name("bound_identifier"))
                .and_then(|id| id.utf8_text(source).ok());
            let is_lit_arr = child
                .child_by_field_name("value")
                .filter(|v| v.kind() == "array_literal")
                .is_some_and(is_literal_string_array);
            if is_let && bound_name == Some(name) && is_lit_arr {
                return true;
            }
        }
        parent = scope.parent();
    }
    false
}

fn unescape_quote_only(body: &str) -> Option<String> {
    let mut saw_escaped_quote = false;
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if chars.next() == Some('"') {
                saw_escaped_quote = true;
                out.push('"');
                continue;
            }
            return None;
        }
        out.push(ch);
    }
    saw_escaped_quote.then_some(out)
}

fn max_quote_hash_run(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut best = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes.get(idx) == Some(&b'"') {
            let mut run = 0usize;
            while bytes.get(idx + 1 + run) == Some(&b'#') {
                run += 1;
            }
            best = best.max(run);
            idx += 1 + run;
        } else {
            idx += 1;
        }
    }
    best
}

fn contains_unescaped_seq(text: &str, escape_byte: u8) -> bool {
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    while idx + 1 < bytes.len() {
        if bytes.get(idx) == Some(&b'\\') {
            if bytes.get(idx + 1) == Some(&escape_byte) {
                return true;
            }
            idx += 2;
        } else {
            idx += 1;
        }
    }
    false
}

fn has_non_trailing_escaped_newline(body: &str) -> bool {
    let bytes = body.as_bytes();
    let mut idx = 0usize;
    while idx + 1 < bytes.len() {
        if bytes.get(idx) == Some(&b'\\') {
            if bytes.get(idx + 1) == Some(&b'n') && idx + 2 < bytes.len() {
                return true;
            }
            idx += 2;
        } else {
            idx += 1;
        }
    }
    false
}

fn ends_with_unescaped_newline(body: &str) -> bool {
    let Some(prefix) = body.strip_suffix(r"\n") else {
        return false;
    };
    let backslashes = prefix.bytes().rev().take_while(|&b| b == b'\\').count();
    backslashes.is_multiple_of(2)
}

fn prev_meaningful_sibling(node: Node<'_>) -> Option<Node<'_>> {
    let mut sib = node.prev_named_sibling();
    while let Some(cur) = sib {
        if !matches!(cur.kind(), "comment" | "multiline_comment") {
            return Some(cur);
        }
        sib = cur.prev_named_sibling();
    }
    None
}

fn find_child_with_node_name<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|c| c.kind() == kind)
}

fn find_string_descendant(node: Node<'_>) -> Option<Node<'_>> {
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        if matches!(cur.kind(), "line_string_literal" | "raw_string_literal") {
            return Some(cur);
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    None
}
