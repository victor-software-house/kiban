//! Remaining Rust template parity rules (`no-chained-unwrap`,
//! `no-discarded-test-error`, `no-literal-line-join`,
//! `no-raw-manifest-dir-in-it`, `no-raw-manifest-dir-in-tests`,
//! `no-stuttering-call`, and `no-tuple-clone-fanout`).

use std::collections::BTreeMap;

use globset::GlobSet;
use kiban_core::{diagnostic::Diagnostic, error::KibanError, plan::Plan};
use kiban_syntax::{Node, rust_scope::is_in_rust_test_code};
use serde::Deserialize;

use super::declarative_tests::compile_fixture_support_globs;
use crate::{
    checks::parse_rule_config,
    rules::{push_error_diag, rule_enabled},
};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FixtureSupportOptions {
    #[serde(default)]
    fixture_support_globs: Vec<String>,
}

pub(super) fn compile_fixture_support_rule(
    plan: &Plan,
    rule_id: &str,
) -> Result<Option<GlobSet>, KibanError> {
    if !rule_enabled(&plan.disabled, rule_id) {
        return Ok(None);
    }
    let opts: FixtureSupportOptions = parse_rule_config(plan, rule_id)?;
    compile_fixture_support_globs(&opts.fixture_support_globs).map(Some)
}

pub(super) fn check_no_chained_unwrap(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_chained = has_empty_args(node, source)
        && node
            .child_by_field_name("function")
            .filter(|func| func.kind() == "field_expression" && field_is(*func, source, "unwrap"))
            .and_then(|func| func.child_by_field_name("value"))
            .filter(|inner| inner.kind() == "call_expression" && has_empty_args(*inner, source))
            .and_then(|inner| inner.child_by_field_name("function"))
            .filter(|f| f.kind() == "field_expression")
            .is_some_and(|f| field_is(f, source, "unwrap"));
    if is_chained {
        push_error_diag(
            path,
            node,
            "rust/no-chained-unwrap",
            "Chained .unwrap().unwrap() hides which layer failed",
            "Propagate with `??`, wrap a task handle, or name both layers with `.expect(...)`.",
            out,
        );
    }
}

pub(super) fn check_no_discarded_test_error(
    excluded: &GlobSet,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if excluded.is_match(path) || !is_in_rust_test_code(path, node, source) {
        return;
    }
    let discarded = match node.kind() {
        "let_declaration" => {
            node.child_by_field_name("pattern")
                .and_then(|p| p.utf8_text(source).ok())
                == Some("_")
                && node
                    .child_by_field_name("value")
                    .is_some_and(|v| is_unwrap_err_call(v, source))
        }
        "expression_statement" => {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .any(|child| is_unwrap_err_call(child, source))
        }
        _ => false,
    };
    if discarded {
        push_error_diag(
            path,
            node,
            "rust/no-discarded-test-error",
            "Test discards .unwrap_err() or .expect_err() without checking the error",
            "Bind the error and assert its variant or snapshot it with insta::assert_snapshot!.",
            out,
        );
    }
}

pub(super) fn check_no_literal_line_join_call(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_literal = is_newline_or_empty_join_or_concat(node, source)
        && node
            .child_by_field_name("function")
            .filter(|func| func.kind() == "field_expression")
            .and_then(|func| func.child_by_field_name("value"))
            .is_some_and(|receiver| {
                is_literal_string_list(receiver, source)
                    || (receiver.kind() == "identifier"
                        && receiver.utf8_text(source).is_ok_and(|name| {
                            has_enclosing_literal_list_binding(node, name, source)
                        }))
            });
    if is_literal {
        push_error_diag(
            path,
            node,
            "rust/no-literal-line-join",
            "String literal assembled with .join() or .concat() instead of a literal or indoc!",
            "Write one literal string, indoc!/formatdoc!, or a fixture under tests/fixtures/.",
            out,
        );
    }
}

pub(super) fn check_no_literal_line_join_binary(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let matched = node
        .child_by_field_name("operator")
        .and_then(|o| o.utf8_text(source).ok())
        == Some("+")
        && node
            .child_by_field_name("right")
            .is_some_and(is_rust_string_lit)
        && node
            .child_by_field_name("left")
            .filter(|left| left.kind() == "call_expression")
            .is_some_and(|left| is_owned_string_literal_call(left, source));
    if matched {
        push_error_diag(
            path,
            node,
            "rust/no-literal-line-join",
            "String literal assembled with literal + instead of a plain literal or indoc!",
            "Write one literal string, indoc!/formatdoc!, or a fixture under tests/fixtures/.",
            out,
        );
    }
}

pub(super) fn check_no_raw_manifest_dir_in_it(
    excluded: &GlobSet,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if excluded.is_match(path) || !is_it_or_tests_file(path) {
        return;
    }
    if is_env_cargo_manifest_dir(node, source) {
        push_error_diag(
            path,
            node,
            "rust/no-raw-manifest-dir-in-it",
            "Integration test resolves CARGO_MANIFEST_DIR by hand instead of fixture helpers",
            r#"Load committed fixtures via ctl-fixture or rstest #[files("tests/fixtures/...")]."#,
            out,
        );
    }
}

pub(super) fn check_no_raw_manifest_dir_in_tests(
    excluded: &GlobSet,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if excluded.is_match(path)
        || !is_in_rust_test_code(path, node, source)
        || is_inside_cfg_doctest(node, source)
    {
        return;
    }
    if is_env_cargo_manifest_dir(node, source) {
        push_error_diag(
            path,
            node,
            "rust/no-raw-manifest-dir-in-tests",
            "Test resolves CARGO_MANIFEST_DIR by hand instead of declarative fixture helpers",
            r#"Load committed fixtures via ctl-fixture or rstest #[files("tests/fixtures/...")]."#,
            out,
        );
    }
}

pub(super) fn check_no_stuttering_call(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if let Some(func) = node
        .child_by_field_name("function")
        .filter(|f| f.kind() == "scoped_identifier")
        && let Some((mod_name, fn_name)) = func
            .child_by_field_name("path")
            .filter(|p| p.kind() == "identifier")
            .and_then(|p| p.utf8_text(source).ok())
            .zip(
                func.child_by_field_name("name")
                    .filter(|n| n.kind() == "identifier")
                    .and_then(|n| n.utf8_text(source).ok()),
            )
        && mod_name == fn_name
        && mod_name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase())
        && mod_name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        push_error_diag(
            path,
            func,
            "rust/no-stuttering-call",
            &format!("Import stuttering `{mod_name}::{fn_name}(...)` call with `use`"),
            "Add `use foo::foo;` at the top of the file and call `foo(...)` directly.",
            out,
        );
    }
}

pub(super) fn check_no_tuple_clone_fanout(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut cursor = node.walk();
    for elem in node.named_children(&mut cursor) {
        if let Some(target) = clone_receiver_text(elem, source) {
            let entry = counts.entry(target).or_insert(0);
            *entry += 1;
            if *entry == 3 {
                push_error_diag(
                    path,
                    node,
                    "rust/no-tuple-clone-fanout",
                    "Tuple fans out three or more identical .clone() copies of one value",
                    "Share a reference or helper closure instead of cloning one value repeatedly.",
                    out,
                );
                return;
            }
        }
    }
}

fn has_empty_args(call: Node<'_>, source: &[u8]) -> bool {
    call.child_by_field_name("arguments")
        .and_then(|a| a.utf8_text(source).ok())
        .is_some_and(|raw| {
            raw.strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .is_some_and(|inner| inner.trim().is_empty())
        })
}

fn field_is(field_expr: Node<'_>, source: &[u8], name: &str) -> bool {
    field_expr
        .child_by_field_name("field")
        .filter(|f| f.kind() == "field_identifier")
        .and_then(|f| f.utf8_text(source).ok())
        == Some(name)
}

fn is_unwrap_err_call(node: Node<'_>, source: &[u8]) -> bool {
    node.kind() == "call_expression"
        && node
            .child_by_field_name("function")
            .filter(|f| f.kind() == "field_expression")
            .and_then(|f| f.child_by_field_name("field"))
            .filter(|id| id.kind() == "field_identifier")
            .and_then(|id| id.utf8_text(source).ok())
            .is_some_and(|name| matches!(name, "unwrap_err" | "expect_err"))
}

fn is_newline_or_empty_join_or_concat(call: Node<'_>, source: &[u8]) -> bool {
    let Some((func, args)) = call
        .child_by_field_name("function")
        .filter(|func| func.kind() == "field_expression")
        .zip(
            call.child_by_field_name("arguments")
                .and_then(|a| a.utf8_text(source).ok()),
        )
    else {
        return false;
    };
    let inner = args
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .map(str::trim);
    matches!(
        (
            func.child_by_field_name("field")
                .and_then(|f| f.utf8_text(source).ok()),
            inner,
        ),
        (Some("join"), Some(r#""""# | r#""\n""#)) | (Some("concat"), Some(""))
    )
}

fn is_rust_string_lit(node: Node<'_>) -> bool {
    matches!(node.kind(), "string_literal" | "raw_string_literal")
}

fn is_literal_string_array(node: Node<'_>, source: &[u8]) -> bool {
    match node.kind() {
        "array_expression" => {
            let mut count = 0usize;
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if is_rust_string_lit(child) {
                    count += 1;
                } else if !matches!(
                    child.kind(),
                    "[" | "]" | "," | "line_comment" | "block_comment"
                ) {
                    return false;
                }
            }
            count >= 2
        }
        "macro_invocation" => {
            let is_vec = node
                .child_by_field_name("macro")
                .and_then(|m| m.utf8_text(source).ok())
                .is_some_and(|name| matches!(name, "vec" | "std::vec" | "alloc::vec"));
            let mut cursor = node.walk();
            let Some(tt) = is_vec
                .then(|| {
                    node.children(&mut cursor)
                        .find(|c| c.kind() == "token_tree")
                })
                .flatten()
            else {
                return false;
            };
            let mut count = 0usize;
            let mut tc = tt.walk();
            for child in tt.children(&mut tc) {
                if is_rust_string_lit(child) {
                    count += 1;
                } else if !matches!(
                    child.kind(),
                    "[" | "]" | "(" | ")" | "{" | "}" | "," | "line_comment" | "block_comment"
                ) {
                    return false;
                }
            }
            count >= 2
        }
        _ => false,
    }
}

fn is_literal_string_list(node: Node<'_>, source: &[u8]) -> bool {
    match node.kind() {
        "array_expression" | "macro_invocation" => is_literal_string_array(node, source),
        "reference_expression" => node
            .child_by_field_name("value")
            .is_some_and(|v| is_literal_string_array(v, source)),
        "parenthesized_expression" => {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .any(|c| is_literal_string_list(c, source))
        }
        _ => false,
    }
}

fn has_enclosing_literal_list_binding(node: Node<'_>, name: &str, source: &[u8]) -> bool {
    let mut parent = node.parent();
    while let Some(scope) = parent {
        let mut cursor = scope.walk();
        for child in scope.named_children(&mut cursor) {
            let matches_binding = match child.kind() {
                "const_item" | "static_item" => {
                    child
                        .child_by_field_name("name")
                        .and_then(|n| n.utf8_text(source).ok())
                        == Some(name)
                        && child
                            .child_by_field_name("value")
                            .is_some_and(|v| is_literal_string_list(v, source))
                }
                "let_declaration" => {
                    let mut lc = child.walk();
                    let is_mut = child
                        .children(&mut lc)
                        .any(|c| c.kind() == "mutable_specifier");
                    !is_mut
                        && child
                            .child_by_field_name("pattern")
                            .and_then(|p| p.utf8_text(source).ok())
                            == Some(name)
                        && child
                            .child_by_field_name("value")
                            .is_some_and(|v| is_literal_string_list(v, source))
                }
                _ => false,
            };
            if matches_binding {
                return true;
            }
        }
        parent = scope.parent();
    }
    false
}

fn is_owned_string_literal_call(call: Node<'_>, source: &[u8]) -> bool {
    call.child_by_field_name("function").is_some_and(|func| {
        if func.kind() == "field_expression" {
            has_empty_args(call, source)
                && func
                    .child_by_field_name("field")
                    .and_then(|f| f.utf8_text(source).ok())
                    .is_some_and(|m| matches!(m, "to_owned" | "to_string"))
                && func
                    .child_by_field_name("value")
                    .is_some_and(is_rust_string_lit)
        } else {
            func.utf8_text(source).is_ok_and(|name| {
                matches!(
                    name,
                    "String::from" | "std::string::String::from" | "alloc::string::String::from"
                )
            }) && call.child_by_field_name("arguments").is_some_and(|args| {
                let mut cursor = args.walk();
                let mut named = args
                    .named_children(&mut cursor)
                    .filter(|c| !matches!(c.kind(), "line_comment" | "block_comment"));
                let first = named.next();
                first.is_some_and(|only| named.next().is_none() && is_rust_string_lit(only))
            })
        }
    })
}

fn is_env_cargo_manifest_dir(node: Node<'_>, source: &[u8]) -> bool {
    let is_env = node
        .child_by_field_name("macro")
        .and_then(|m| m.utf8_text(source).ok())
        .is_some_and(|name| matches!(name, "env" | "core::env" | "std::env"));
    if !is_env {
        return false;
    }
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|c| c.kind() == "token_tree")
        .and_then(|tt| tt.utf8_text(source).ok())
        .is_some_and(|raw| {
            let trimmed = raw
                .trim()
                .strip_prefix(['(', '[', '{'])
                .and_then(|s| s.strip_suffix([')', ']', '}']))
                .map_or("", str::trim);
            let first_arg = trimmed.split(',').next().map_or("", str::trim);
            first_arg
                .strip_prefix('r')
                .unwrap_or(first_arg)
                .trim_matches('#')
                == r#""CARGO_MANIFEST_DIR""#
        })
}

fn is_it_or_tests_file(path: &str) -> bool {
    path == "tests.rs"
        || path.ends_with("/tests.rs")
        || path.starts_with("tests/")
        || path.contains("/tests/")
}

fn is_inside_cfg_doctest(node: Node<'_>, source: &[u8]) -> bool {
    let mut cur = Some(node);
    while let Some(item) = cur {
        let mut sib = item.prev_sibling();
        while let Some(prev) = sib {
            if prev.kind() == "attribute_item" {
                if let Ok(text) = prev.utf8_text(source) {
                    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                    if compact == "#[cfg(doctest)]" {
                        return true;
                    }
                }
                sib = prev.prev_sibling();
                continue;
            }
            if matches!(prev.kind(), "line_comment" | "block_comment") {
                sib = prev.prev_sibling();
                continue;
            }
            break;
        }
        cur = item.parent();
    }
    false
}

fn clone_receiver_text(node: Node<'_>, source: &[u8]) -> Option<String> {
    let func = (node.kind() == "call_expression" && has_empty_args(node, source))
        .then(|| node.child_by_field_name("function"))
        .flatten()
        .filter(|func| func.kind() == "field_expression" && field_is(*func, source, "clone"))?;
    let val = func.child_by_field_name("value")?;
    let raw = val.utf8_text(source).ok()?;
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    (!compact.is_empty()).then_some(compact)
}
