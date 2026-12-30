//! Wrapper word and error-check tag helpers for call-site bags.

use std::collections::BTreeSet;

use kiban_syntax::Node;
#[cfg(test)]
use kiban_syntax::{Parser, lang::Language};

use super::extract::is_auth_guard_callee;
use crate::drift::{slice_text, split_ident_words};

const ERROR_COMBINATOR_METHODS: &[&str] = &[
    "ok",
    "err",
    "is_ok",
    "is_err",
    "map_err",
    "or_else",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
    "inspect_err",
];

/// Parses `source` with `lang` and scans code tokens for wrapper tags.
#[cfg(test)]
pub(super) fn collect_wrapper_tags_for_lang(
    lang: Language,
    source: &str,
    tags: &mut BTreeSet<String>,
) {
    let mut parser = Parser::new();
    if let Some(grammar) = lang.try_grammar()
        && parser.set_language(&grammar).is_ok()
        && let Some(tree) = parser.parse(source, None)
    {
        collect_wrapper_tags_from_node(tree.root_node(), source.as_bytes(), tags);
    }
}

/// Scans Tree-sitter code tokens under `scope`, skipping string and comment
/// syntax nodes cleanly across all languages.
pub(super) fn collect_wrapper_tags_from_node(
    scope: Node<'_>,
    bytes: &[u8],
    tags: &mut BTreeSet<String>,
) {
    let code = collect_non_trivia_code(scope, bytes);
    scan_code_for_wrapper_tags(&code, tags);
}

fn scan_code_for_wrapper_tags(code: &str, tags: &mut BTreeSet<String>) {
    if contains_ascii_ci(code, b"err != nil") {
        tags.insert("WRAP:error_check".to_owned());
    }
    for ident in code.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')) {
        if ident.is_empty() {
            continue;
        }
        if ident.eq_ignore_ascii_case("check_perm") || is_auth_guard_callee(ident) {
            tags.insert("WRAP:auth".to_owned());
        }
        for word in split_ident_words(ident) {
            match word.as_str() {
                "timeout" | "timeouts" | "deadline" | "deadlines" => {
                    tags.insert("WRAP:timeout".to_owned());
                }
                "retry" | "retries" | "retrying" | "backoff" => {
                    tags.insert("WRAP:retry".to_owned());
                }
                "lock" | "locks" | "locked" | "rlock" | "wlock" | "rwlock" | "mutex"
                | "rwmutex" | "semaphore" | "lockguard" => {
                    tags.insert("WRAP:lock".to_owned());
                }
                "catch" | "except" => {
                    tags.insert("WRAP:error_check".to_owned());
                }
                _ => {}
            }
        }
    }
}

fn collect_non_trivia_code(scope: Node<'_>, bytes: &[u8]) -> String {
    let mut out = String::with_capacity(scope.end_byte().saturating_sub(scope.start_byte()));
    let mut cursor = scope.walk();
    loop {
        let node = cursor.node();
        let skipped = is_comment_or_string_node(node);
        if skipped {
            out.push(' ');
        } else if node.child_count() == 0
            && let Some(text) = slice_text(node, bytes)
        {
            if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                out.push(' ');
            }
            out.push_str(text);
        }
        if !skipped && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn is_comment_or_string_node(node: Node<'_>) -> bool {
    let kind = node.kind();
    if matches!(
        kind,
        "string" | "template_string" | "raw_string_literal" | "heredoc_body"
    ) {
        return !has_string_interpolation(node);
    }
    matches!(
        kind,
        "comment"
            | "line_comment"
            | "block_comment"
            | "multiline_comment"
            | "comment_content"
            | "string_literal"
            | "char_literal"
            | "rune_literal"
            | "interpreted_string_literal"
            | "ansi_c_string"
            | "string_content"
            | "string_fragment"
            | "string_start"
            | "string_end"
            | "line_str_text"
            | "multi_line_str_text"
            | "str_escaped_char"
            | "raw_str_part"
            | "raw_str_end_part"
            | "raw_str_continuing_indicator"
            | "raw_string_literal_content"
            | "escape_sequence"
            | "dollar_escape"
            | "heredoc_content"
            | "heredoc_start"
            | "heredoc_end"
            | "raw_string"
            | "regex_pattern"
            | "regex_literal"
    )
}

fn has_string_interpolation(node: Node<'_>) -> bool {
    let mut walk = node.walk();
    node.named_children(&mut walk).any(|child| {
        matches!(
            child.kind(),
            "template_substitution"
                | "interpolation"
                | "interpolated_expression"
                | "raw_str_interpolation"
                | "command_substitution"
                | "arithmetic_expansion"
                | "expansion"
                | "simple_expansion"
        )
    })
}

/// Returns `true` when `node` returns a `Result`/`Option`, checks it with
/// `match`/`if let`/`let-else` over `Ok`/`Err`/`Some`/`None`, or chains a safe
/// error helper.
pub(super) fn call_handles_or_propagates_error(node: Node<'_>, bytes: &[u8]) -> bool {
    let mut value = node;
    while let Some(parent) = value.parent().filter(|p| p.kind() == "await_expression") {
        value = parent;
    }
    is_error_combinator_chain(value, bytes)
        || is_result_let_else(value, bytes)
        || is_matched_result_scrutinee(value, bytes)
        || is_direct_result_return(value, bytes)
}

fn is_error_combinator_chain(node: Node<'_>, bytes: &[u8]) -> bool {
    let Some(parent) = node.parent().filter(|p| p.kind() == "field_expression") else {
        return false;
    };
    parent
        .child_by_field_name("value")
        .is_some_and(|val| val.id() == node.id())
        && parent
            .child_by_field_name("field")
            .and_then(|field| slice_text(field, bytes))
            .is_some_and(|name| ERROR_COMBINATOR_METHODS.contains(&name.trim()))
}

fn is_result_let_else(node: Node<'_>, bytes: &[u8]) -> bool {
    node.parent().is_some_and(|parent| {
        parent.kind() == "let_declaration"
            && parent.child_by_field_name("alternative").is_some()
            && parent
                .child_by_field_name("value")
                .is_some_and(|val| val.id() == node.id())
            && parent
                .child_by_field_name("pattern")
                .and_then(|pat| slice_text(pat, bytes))
                .is_some_and(pattern_has_result_or_option_variant)
    })
}

fn is_matched_result_scrutinee(node: Node<'_>, bytes: &[u8]) -> bool {
    node.parent().is_some_and(|parent| {
        parent
            .child_by_field_name("value")
            .is_some_and(|val| val.id() == node.id())
            && match parent.kind() {
                "let_condition" => parent
                    .child_by_field_name("pattern")
                    .and_then(|pat| slice_text(pat, bytes))
                    .is_some_and(pattern_has_result_or_option_variant),
                "match_expression" => parent.child_by_field_name("body").is_some_and(|body| {
                    let mut walk = body.walk();
                    body.named_children(&mut walk).any(|arm| {
                        arm.kind() == "match_arm"
                            && arm
                                .child_by_field_name("pattern")
                                .and_then(|pat| slice_text(pat, bytes))
                                .is_some_and(pattern_has_result_or_option_variant)
                    })
                }),
                _ => false,
            }
    })
}

fn pattern_has_result_or_option_variant(pattern_text: &str) -> bool {
    pattern_text
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .any(|tok| matches!(tok, "Ok" | "Err" | "Some" | "None"))
}

fn is_direct_result_return(node: Node<'_>, bytes: &[u8]) -> bool {
    let mut cur = node;
    while let Some(parent) = cur.parent() {
        match parent.kind() {
            "return_expression" => return true,
            "function_item" => {
                return parent
                    .child_by_field_name("return_type")
                    .and_then(|ty| slice_text(ty, bytes))
                    .is_some_and(|ty| ty.contains("Result") || ty.contains("Option"));
            }
            "block" => {
                let mut walk = parent.walk();
                let is_tail = parent
                    .named_children(&mut walk)
                    .filter(|child| !child.is_extra())
                    .last()
                    .is_some_and(|last| last.id() == cur.id());
                if !is_tail {
                    return false;
                }
            }
            "else_clause" | "parenthesized_expression" | "match_block" => {}
            "match_expression" => {
                if cur.kind() != "match_block" {
                    return false;
                }
            }
            "if_expression" => {
                let is_branch = parent
                    .child_by_field_name("consequence")
                    .is_some_and(|branch| branch.id() == cur.id())
                    || parent
                        .child_by_field_name("alternative")
                        .is_some_and(|branch| branch.id() == cur.id());
                if !is_branch {
                    return false;
                }
            }
            "match_arm" => {
                if parent
                    .child_by_field_name("value")
                    .is_none_or(|val| val.id() != cur.id())
                {
                    return false;
                }
            }
            _ => return false,
        }
        cur = parent;
    }
    false
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .as_bytes()
            .windows(needle.len())
            .any(|win| win.eq_ignore_ascii_case(needle))
}
