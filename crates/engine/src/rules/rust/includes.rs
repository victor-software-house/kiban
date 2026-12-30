//! Include macro placement and safe path rules (`include!`, `include_str!`,
//! `include_bytes!`).

use globset::GlobSet;
use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use kiban_syntax::{
    Node, node_span,
    rust_scope::{is_in_rust_test_code, split_top_level_args},
};

pub(super) fn check_include_placement(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    asset_modules: &GlobSet,
    out: &mut Vec<Diagnostic>,
) {
    if is_include_macro(node, source)
        && !asset_modules.is_match(path)
        && !is_in_rust_test_code(path, node, source)
        && !macro_token_tree_text(node, source)
            .is_some_and(|tokens| starts_with_concat_env(tokens, "OUT_DIR"))
    {
        out.push(
            Diagnostic::builder()
                .rule_id("rust/include-placement")
                .path(path)
                .span(node_span(node))
                .severity(Severity::Error)
                .message("file embed macro used outside an asset module or test code")
                .note("Move static embeds into src/assets.rs as named constants.")
                .build(),
        );
    }
}

pub(super) fn check_include_parent_path(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if is_include_macro(node, source)
        && let Some(tokens) = macro_token_tree_text(node, source)
        && !is_safe_include_tokens(tokens)
    {
        out.push(
            Diagnostic::builder()
                .rule_id("rust/include-parent-path")
                .path(path)
                .span(node_span(node))
                .severity(Severity::Error)
                .message(
                    "include path climbs with .., uses backslashes, is absolute, or is computed",
                )
                .note(
                    r#"Pass a relative forward-slash literal or concat!(env!("OUT_DIR"), "...")."#,
                )
                .build(),
        );
    }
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
    if macro_token_tree_text(node, source)
        .is_some_and(|tokens| starts_with_concat_env(tokens, "CARGO_MANIFEST_DIR"))
    {
        out.push(
            Diagnostic::builder()
                .rule_id("rust/concat-manifest-dir")
                .path(path)
                .span(node_span(node))
                .severity(Severity::Error)
                .message("CARGO_MANIFEST_DIR include path used outside test code")
                .note("Move production embedded files under src/assets/ with a relative path.")
                .build(),
        );
    }
}

pub(super) fn check_concat_macro(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_concat = node
        .child_by_field_name("macro")
        .and_then(|mac| mac.utf8_text(source).ok())
        .is_some_and(|name| name.rsplit("::").next() == Some("concat"));
    let allowed_env = node.utf8_text(source).is_ok_and(|full_text| {
        full_text.contains("OUT_DIR") || full_text.contains("CARGO_MANIFEST_DIR")
    });
    if is_concat && !allowed_env {
        out.push(
            Diagnostic::builder()
                .rule_id("rust/concat-macro")
                .path(path)
                .span(node_span(node))
                .severity(Severity::Error)
                .message("concat! joins strings inline instead of using indoc! or formatdoc!")
                .note("Replace concat! with indoc!, formatdoc!, or a fixture file.")
                .build(),
        );
    }
}

fn is_include_macro(node: Node<'_>, source: &[u8]) -> bool {
    node.child_by_field_name("macro")
        .and_then(|mac| mac.utf8_text(source).ok())
        .is_some_and(|name| {
            let rest = name
                .strip_prefix("core::")
                .or_else(|| name.strip_prefix("std::"))
                .unwrap_or(name);
            matches!(rest, "include" | "include_str" | "include_bytes")
        })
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
    let trimmed = text.trim();
    trimmed
        .strip_prefix("core::")
        .or_else(|| trimmed.strip_prefix("std::"))
        .unwrap_or(trimmed)
}

fn strip_parens(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    trimmed.strip_prefix('(')?.strip_suffix(')').map(str::trim)
}

fn starts_with_concat_env(tokens: &str, env_var: &str) -> bool {
    let quoted = format!(r#""{env_var}""#);
    strip_parens(tokens)
        .and_then(|inner| strip_std_prefix(inner).strip_prefix("concat!"))
        .and_then(strip_parens)
        .and_then(|concat_args| strip_std_prefix(concat_args).strip_prefix("env!"))
        .and_then(|after_env_bang| after_env_bang.trim_start().strip_prefix('('))
        .and_then(|env_rest| env_rest.trim_start().strip_prefix(&quoted))
        .is_some_and(|tail| tail.trim_start().starts_with(')'))
}

fn is_safe_include_tokens(tokens: &str) -> bool {
    let Some(inner) = strip_parens(tokens).map(|raw| raw.trim_end_matches(',').trim()) else {
        return false;
    };
    parse_plain_string_literal(inner).map_or_else(
        || {
            strip_std_prefix(inner)
                .strip_prefix("concat!")
                .and_then(strip_parens)
                .is_some_and(|raw_args| {
                    let args = split_top_level_args(raw_args.trim_end_matches(',').trim());
                    args.split_first()
                        .filter(|(first, tail)| !tail.is_empty() && is_allowed_env_call(first))
                        .and_then(|(_, tail)| {
                            tail.iter()
                                .map(|seg| parse_plain_string_literal(seg))
                                .collect::<Option<String>>()
                        })
                        .is_some_and(|joined| !joined.split('/').any(|seg| seg == ".."))
                })
        },
        is_safe_relative_path,
    )
}

fn is_allowed_env_call(arg: &str) -> bool {
    strip_std_prefix(arg)
        .strip_prefix("env!")
        .and_then(strip_parens)
        .is_some_and(|env_arg| matches!(env_arg, r#""OUT_DIR""# | r#""CARGO_MANIFEST_DIR""#))
}

fn parse_plain_string_literal(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix('"')?.strip_suffix('"')?;
    if inner.contains('"') || inner.contains('\\') {
        return None;
    }
    Some(inner)
}

fn is_safe_relative_path(path: &str) -> bool {
    !path.starts_with('/')
        && !matches!(
            path.as_bytes(),
            [drive, b':', ..] if drive.is_ascii_alphabetic()
        )
        && !path.split('/').any(|seg| seg == "..")
}
