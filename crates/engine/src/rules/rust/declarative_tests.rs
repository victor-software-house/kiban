//! Declarative Rust test rules (`rust/no-imperative-test-fs`,
//! `rust/no-contains-chain-assert`, and `rust/no-indoc-assert-eq`).

use globset::GlobSet;
use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{Plan, Severity},
};
use kiban_syntax::{
    Node, node_span,
    rust_scope::{has_test_fn_attribute, is_in_rust_test_code},
};
use serde::Deserialize;

use super::hygiene::{compact_text, emit_diag, resolve_rule_config};
use crate::{checks::parse_rule_config, files::compile_glob_set, rules::rule_enabled};

/// Rule ID flagging direct filesystem setup calls in Rust test functions.
pub(super) const NO_IMPERATIVE_TEST_FS_RULE: &str = "rust/no-imperative-test-fs";

/// Rule ID flagging test functions with repeated `assert!(...contains(...))`
/// checks.
pub(super) const NO_CONTAINS_CHAIN_ASSERT_RULE: &str = "rust/no-contains-chain-assert";

/// Rule ID flagging test `assert_eq!` calls with `indoc!` or `formatdoc!`.
pub(super) const NO_INDOC_ASSERT_EQ_RULE: &str = "rust/no-indoc-assert-eq";

const DEFAULT_MIN_CONTAINS_ASSERTS: usize = 3;

const DEFAULT_FIXTURE_SUPPORT_GLOBS: &[&str] = &[
    "**/test_support/**",
    "**/*-test-support/**",
    "**/tests/it/common.rs",
    "**/tests/it/common/**",
    "**/fixture.rs",
    "**/ctl-fixture/**",
];

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImperativeFsOptions {
    #[serde(default)]
    fixture_support_globs: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContainsChainOptions {
    min_asserts: Option<usize>,
    #[serde(default)]
    fixture_support_globs: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndocAssertEqOptions {
    #[serde(default)]
    fixture_support_globs: Vec<String>,
}

#[derive(Debug)]
pub(super) struct ImperativeTestFsConfig {
    excluded_globs: GlobSet,
}

#[derive(Debug)]
pub(super) struct ContainsChainConfig {
    min_asserts: usize,
    excluded_globs: GlobSet,
}

#[derive(Debug)]
pub(super) struct IndocAssertEqConfig {
    severity: Severity,
    excluded_globs: GlobSet,
}

pub(super) fn compile_imperative_test_fs(
    plan: &Plan,
) -> Result<Option<ImperativeTestFsConfig>, KibanError> {
    if !rule_enabled(&plan.disabled, NO_IMPERATIVE_TEST_FS_RULE) {
        return Ok(None);
    }
    let opts: ImperativeFsOptions = parse_rule_config(plan, NO_IMPERATIVE_TEST_FS_RULE)?;
    let excluded_globs = compile_fixture_support_globs(&opts.fixture_support_globs)?;
    Ok(Some(ImperativeTestFsConfig { excluded_globs }))
}

pub(super) fn compile_contains_chain_assert(
    plan: &Plan,
) -> Result<Option<ContainsChainConfig>, KibanError> {
    if !rule_enabled(&plan.disabled, NO_CONTAINS_CHAIN_ASSERT_RULE) {
        return Ok(None);
    }
    let opts: ContainsChainOptions = parse_rule_config(plan, NO_CONTAINS_CHAIN_ASSERT_RULE)?;
    let min_asserts = opts.min_asserts.unwrap_or(DEFAULT_MIN_CONTAINS_ASSERTS);
    if min_asserts == 0 {
        Err(KibanError::out_of_range(
            format!("{NO_CONTAINS_CHAIN_ASSERT_RULE}.min_asserts"),
            min_asserts,
            "must be at least 1",
        ))
    } else {
        let excluded_globs = compile_fixture_support_globs(&opts.fixture_support_globs)?;
        Ok(Some(ContainsChainConfig {
            min_asserts,
            excluded_globs,
        }))
    }
}

pub(super) fn compile_indoc_assert_eq(
    plan: &Plan,
) -> Result<Option<IndocAssertEqConfig>, KibanError> {
    let Some(resolved) =
        resolve_rule_config::<IndocAssertEqOptions>(plan, NO_INDOC_ASSERT_EQ_RULE, Severity::Warn)?
    else {
        return Ok(None);
    };
    let excluded_globs = compile_fixture_support_globs(&resolved.options.fixture_support_globs)?;
    Ok(Some(IndocAssertEqConfig {
        severity: resolved.severity,
        excluded_globs,
    }))
}

pub(super) fn compile_fixture_support_globs(configured: &[String]) -> Result<GlobSet, KibanError> {
    if configured.is_empty() {
        let defaults: Vec<String> = DEFAULT_FIXTURE_SUPPORT_GLOBS
            .iter()
            .map(|glob| (*glob).to_owned())
            .collect();
        compile_glob_set(&defaults)
    } else {
        compile_glob_set(configured)
    }
}

pub(super) fn check_no_imperative_test_fs(
    config: &ImperativeTestFsConfig,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if !config.excluded_globs.is_match(path)
        && call_callee_path(node, source).is_some_and(|callee| is_imperative_fs_callee(&callee))
        && is_in_rust_test_code(path, node, source)
    {
        out.push(Diagnostic {
            rule_id: NO_IMPERATIVE_TEST_FS_RULE.to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "imperative test filesystem setup belongs in a declarative fixture directory or builder"
                .to_owned(),
            note: Some(
                "Put test trees in fixture files under tests/fixtures/ or build them inside a shared test-support fixture module."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

pub(super) fn check_no_contains_chain_assert(
    config: &ContainsChainConfig,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some(body) = (!config.excluded_globs.is_match(path) && has_test_fn_attribute(node, source))
        .then(|| node.child_by_field_name("body"))
        .flatten()
        .filter(|body| body.kind() == "block")
    else {
        return;
    };

    let mut count = 0usize;
    let mut cursor = body.walk();
    for stmt in body.named_children(&mut cursor) {
        if let Some(mac) = direct_macro_invocation(stmt)
            && is_assert_contains_macro(mac, source)
        {
            count += 1;
        }
    }

    if count >= config.min_asserts {
        out.push(Diagnostic {
            rule_id: NO_CONTAINS_CHAIN_ASSERT_RULE.to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: format!(
                "test function has {count} assert!(...contains(...)) checks instead of a snapshot or full-output assertion"
            ),
            note: Some(
                "Assert the full structured output with insta or assert_eq! instead of chaining substring checks."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

pub(super) fn check_no_indoc_assert_eq(
    config: &IndocAssertEqConfig,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let matched = !config.excluded_globs.is_match(path)
        && is_assert_eq_macro(node, source)
        && macro_has_direct_indoc_bang(node, source)
        && is_inside_test_fn(path, node, source);
    if matched {
        emit_diag(
            path,
            node,
            NO_INDOC_ASSERT_EQ_RULE,
            config.severity,
            "test uses assert_eq! with indoc!/formatdoc!; prefer insta::assert_snapshot!",
            "Lock user-facing multi-line output with insta::assert_snapshot! (inline up to 10 lines, file snapshot beyond) instead of hand-maintained indoc! or formatdoc! strings inside assert_eq!.",
            out,
        );
    }
}

fn is_assert_eq_macro(mac: Node<'_>, source: &[u8]) -> bool {
    mac.child_by_field_name("macro")
        .and_then(|name_node| compact_text(name_node, source))
        .is_some_and(|name| {
            matches!(
                name.trim_start_matches("::"),
                "assert_eq" | "std::assert_eq" | "core::assert_eq"
            )
        })
}

fn macro_has_direct_indoc_bang(mac: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = mac.walk();
    mac.children(&mut cursor)
        .find(|child| child.kind() == "token_tree")
        .is_some_and(|tree| {
            let mut tc = tree.walk();
            let mut commas = 0usize;
            tree.children(&mut tc)
                .take_while(|child| {
                    if child.utf8_text(source).ok() == Some(",") {
                        commas += 1;
                    }
                    commas < 2
                })
                .any(|child| {
                    child.kind() == "identifier"
                        && child
                            .utf8_text(source)
                            .is_ok_and(|text| matches!(text, "indoc" | "formatdoc"))
                        && child
                            .next_sibling()
                            .and_then(|sib| sib.utf8_text(source).ok())
                            == Some("!")
                })
        })
}

fn is_inside_test_fn(path: &str, node: Node<'_>, source: &[u8]) -> bool {
    let mut cur = node.parent();
    while let Some(ancestor) = cur {
        if ancestor.kind() == "function_item" {
            return has_test_fn_attribute(ancestor, source)
                || is_in_rust_test_code(path, ancestor, source);
        }
        cur = ancestor.parent();
    }
    false
}

fn call_callee_path(call: Node<'_>, source: &[u8]) -> Option<String> {
    let mut func = call.child_by_field_name("function")?;
    if func.kind() == "generic_function" {
        func = func.child_by_field_name("function")?;
    }
    if !matches!(func.kind(), "scoped_identifier" | "identifier") {
        return None;
    }
    let raw = func.utf8_text(source).ok()?;
    let compact: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    Some(compact.trim_start_matches("::").to_owned())
}

fn is_imperative_fs_callee(callee: &str) -> bool {
    matches!(
        callee,
        "fs::write"
            | "std::fs::write"
            | "fs::create_dir"
            | "std::fs::create_dir"
            | "fs::create_dir_all"
            | "std::fs::create_dir_all"
            | "TempDir::new"
            | "tempfile::TempDir::new"
            | "tempdir"
            | "tempfile::tempdir"
    )
}

fn direct_macro_invocation(stmt: Node<'_>) -> Option<Node<'_>> {
    match stmt.kind() {
        "macro_invocation" => Some(stmt),
        "expression_statement" => {
            let mut cursor = stmt.walk();
            stmt.named_children(&mut cursor)
                .find(|child| child.kind() == "macro_invocation")
        }
        _ => None,
    }
}

fn is_assert_contains_macro(mac: Node<'_>, source: &[u8]) -> bool {
    let is_assert = mac
        .child_by_field_name("macro")
        .and_then(|name_node| name_node.utf8_text(source).ok())
        .is_some_and(|raw_name| {
            let compact: String = raw_name.chars().filter(|ch| !ch.is_whitespace()).collect();
            matches!(
                compact.trim_start_matches("::"),
                "assert" | "std::assert" | "core::assert"
            )
        });
    if !is_assert {
        return false;
    }
    let mut cursor = mac.walk();
    mac.children(&mut cursor)
        .find(|child| child.kind() == "token_tree")
        .is_some_and(|token_tree| token_tree_has_contains_call(token_tree, source))
}

fn token_tree_has_contains_call(tree: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = tree.walk();
    let children: Vec<Node<'_>> = tree.children(&mut cursor).collect();
    for (idx, child) in children.iter().enumerate() {
        let nested_contains =
            child.kind() == "token_tree" && token_tree_has_contains_call(*child, source);
        let direct_contains = child.kind() == "identifier"
            && child.utf8_text(source).is_ok_and(|text| text == "contains")
            && idx
                .checked_sub(1)
                .and_then(|prev| children.get(prev))
                .is_some_and(|prev| prev.utf8_text(source).is_ok_and(|text| text == "."))
            && children.get(idx + 1).is_some_and(|args| {
                args.kind() == "token_tree"
                    && args
                        .utf8_text(source)
                        .is_ok_and(|text| text.starts_with('('))
            });
        if nested_contains || direct_contains {
            return true;
        }
    }
    false
}
