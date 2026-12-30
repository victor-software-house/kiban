//! Wrapper word and error-check tag helpers for call-site bags.

use std::collections::BTreeSet;

use kiban_syntax::Node;

use super::extract::{is_auth_guard_callee, slice_text, split_ident_words};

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

/// Scans non-string, non-comment code text for safety wrapper words.
pub(crate) fn collect_wrapper_tags(text: &str, tags: &mut BTreeSet<String>) {
    let code = strip_strings_and_comments(text);
    if contains_ascii_ci(&code, b"err != nil") {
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
                "lock" | "locks" | "locked" | "rwlock" | "mutex" | "semaphore" | "lockguard" => {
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

/// Returns `true` when `node` returns a `Result`/`Option`, checks it with
/// `match`/`if let`, or chains a safe error helper.
pub(super) fn call_handles_or_propagates_error(node: Node<'_>, bytes: &[u8]) -> bool {
    is_error_combinator_chain(node, bytes)
        || is_matched_scrutinee(node)
        || is_direct_result_return(node, bytes)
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

fn is_matched_scrutinee(node: Node<'_>) -> bool {
    node.parent().is_some_and(|parent| {
        matches!(parent.kind(), "match_expression" | "let_condition")
            && parent
                .child_by_field_name("value")
                .is_some_and(|val| val.id() == node.id())
    })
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
                    .rfind(|child| !child.is_extra())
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
                if !parent
                    .child_by_field_name("value")
                    .is_some_and(|val| val.id() == cur.id())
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

#[derive(Clone, Copy)]
enum ScanState {
    Code,
    LineComment,
    BlockComment,
    DoubleQuoted,
}

fn strip_strings_and_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut state = ScanState::Code;

    while let Some(ch) = chars.next() {
        match state {
            ScanState::Code => match (ch, chars.peek().copied()) {
                ('/', Some('/')) => {
                    let _ = chars.next();
                    out.push(' ');
                    state = ScanState::LineComment;
                }
                ('/', Some('*')) => {
                    let _ = chars.next();
                    out.push(' ');
                    state = ScanState::BlockComment;
                }
                ('"', _) => {
                    out.push(' ');
                    state = ScanState::DoubleQuoted;
                }
                _ => out.push(ch),
            },
            ScanState::LineComment => {
                if ch == '\n' {
                    out.push('\n');
                    state = ScanState::Code;
                }
            }
            ScanState::BlockComment => {
                if ch == '*' && chars.peek().copied() == Some('/') {
                    let _ = chars.next();
                    state = ScanState::Code;
                }
            }
            ScanState::DoubleQuoted => {
                if ch == '\\' {
                    let _ = chars.next();
                } else if ch == '"' || ch == '\n' {
                    state = ScanState::Code;
                }
            }
        }
    }
    out
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .as_bytes()
            .windows(needle.len())
            .any(|win| win.eq_ignore_ascii_case(needle))
}
