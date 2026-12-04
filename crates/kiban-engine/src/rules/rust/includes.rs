//! Include macro placement and safe path rules (`include!`, `include_str!`,
//! `include_bytes!`).

use globset::GlobSet;
use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::Severity;
use kiban_syntax::rust_scope::is_in_rust_test_code;
use kiban_syntax::{Node, node_span};

pub(super) fn check_include_placement(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    asset_modules: &GlobSet,
    out: &mut Vec<Diagnostic>,
) {
    if !is_include_macro(node, source) {
        return;
    }
    if asset_modules.is_match(path) || is_in_rust_test_code(path, node, source) {
        return;
    }
    if let Some(tokens) = macro_token_tree_text(node, source)
        && starts_with_concat_env(tokens, "OUT_DIR")
    {
        return;
    }
    out.push(Diagnostic {
        rule_id: "rust/include-placement".to_owned(),
        path: path.to_owned(),
        span: node_span(node),
        severity: Severity::Error,
        message: "File embed macro used outside an asset module or test code".to_owned(),
        note: Some("Move static embeds into src/assets.rs as named constants.".to_owned()),
        fix: None,
    });
}

pub(super) fn check_include_parent_path(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if !is_include_macro(node, source) {
        return;
    }
    let Some(tokens) = macro_token_tree_text(node, source) else {
        return;
    };
    if is_safe_include_tokens(tokens) {
        return;
    }
    out.push(Diagnostic {
        rule_id: "rust/include-parent-path".to_owned(),
        path: path.to_owned(),
        span: node_span(node),
        severity: Severity::Error,
        message: "Include path climbs with .., uses backslashes, is absolute, or is computed"
            .to_owned(),
        note: Some(
            r#"Pass a relative forward-slash literal or concat!(env!("OUT_DIR"), "...")."#
                .to_owned(),
        ),
        fix: None,
    });
}

pub(super) fn check_concat_manifest_dir(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if !is_include_macro(node, source) || is_in_rust_test_code(path, node, source) {
        return;
    }
    let Some(tokens) = macro_token_tree_text(node, source) else {
        return;
    };
    if starts_with_concat_env(tokens, "CARGO_MANIFEST_DIR") {
        out.push(Diagnostic {
            rule_id: "rust/concat-manifest-dir".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "CARGO_MANIFEST_DIR include path used outside test code".to_owned(),
            note: Some(
                "Move production embedded files under src/assets/ with a relative path.".to_owned(),
            ),
            fix: None,
        });
    }
}

fn is_include_macro(node: Node<'_>, source: &[u8]) -> bool {
    let Some(mac) = node.child_by_field_name("macro") else {
        return false;
    };
    let Ok(name) = mac.utf8_text(source) else {
        return false;
    };
    let rest = name
        .strip_prefix("core::")
        .or_else(|| name.strip_prefix("std::"))
        .unwrap_or(name);
    matches!(rest, "include" | "include_str" | "include_bytes")
}

fn macro_token_tree_text<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "token_tree" {
            return child.utf8_text(source).ok();
        }
    }
    None
}

fn strip_std_prefix(text: &str) -> &str {
    text.trim()
        .strip_prefix("core::")
        .or_else(|| text.trim().strip_prefix("std::"))
        .unwrap_or(text.trim())
}

fn strip_parens(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    trimmed.strip_prefix('(')?.strip_suffix(')').map(str::trim)
}

fn starts_with_concat_env(tokens: &str, env_var: &str) -> bool {
    let Some(inner) = strip_parens(tokens) else {
        return false;
    };
    let after_concat = strip_std_prefix(inner);
    let Some(rest) = after_concat.strip_prefix("concat!") else {
        return false;
    };
    let Some(concat_args) = strip_parens(rest) else {
        return false;
    };
    let after_env = strip_std_prefix(concat_args);
    let Some(after_env_bang) = after_env.strip_prefix("env!") else {
        return false;
    };
    let after_open = after_env_bang.trim_start();
    let Some(env_rest) = after_open.strip_prefix('(') else {
        return false;
    };
    let quoted = format!(r#""{env_var}""#);
    env_rest
        .trim_start()
        .strip_prefix(&quoted)
        .is_some_and(|tail| tail.trim_start().starts_with(')'))
}

fn is_safe_include_tokens(tokens: &str) -> bool {
    let Some(raw_inner) = strip_parens(tokens) else {
        return false;
    };
    let inner = raw_inner.trim_end_matches(',').trim();

    if let Some(lit) = parse_plain_string_literal(inner) {
        return is_safe_relative_path(lit);
    }

    let after_concat = strip_std_prefix(inner);
    let Some(rest) = after_concat.strip_prefix("concat!") else {
        return false;
    };
    let Some(raw_args) = strip_parens(rest) else {
        return false;
    };
    let args = split_macro_args(raw_args.trim_end_matches(',').trim());
    let Some((first, tail)) = args.split_first() else {
        return false;
    };
    if tail.is_empty() || !is_allowed_env_call(first) {
        return false;
    }

    let mut joined = String::new();
    for segment in tail {
        let Some(lit) = parse_plain_string_literal(segment) else {
            return false;
        };
        joined.push_str(lit);
    }
    !joined.split('/').any(|seg| seg == "..")
}

fn is_allowed_env_call(arg: &str) -> bool {
    let after_env = strip_std_prefix(arg);
    let Some(rest) = after_env.strip_prefix("env!") else {
        return false;
    };
    let Some(env_arg) = strip_parens(rest) else {
        return false;
    };
    matches!(env_arg, r#""OUT_DIR""# | r#""CARGO_MANIFEST_DIR""#)
}

fn parse_plain_string_literal(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix('"')?.strip_suffix('"')?;
    if inner.contains('"') || inner.contains('\\') {
        return None;
    }
    Some(inner)
}

fn is_safe_relative_path(path: &str) -> bool {
    if path.starts_with('/') {
        return false;
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    !path.split('/').any(|seg| seg == "..")
}

fn split_macro_args(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut start = 0usize;

    for (idx, &byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                let piece = input[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }

    let tail = input[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}
