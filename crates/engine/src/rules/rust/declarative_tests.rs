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

#[derive(Debug, Clone, Copy)]
enum CompoundAnd {
    Absent,
    Present,
}

#[derive(Debug, Clone, Copy)]
enum ContainsThreshold {
    Default,
    Explicit(usize),
}

impl ContainsThreshold {
    const fn is_violation(self, count: usize, compound: CompoundAnd) -> bool {
        match self {
            Self::Default => {
                matches!(compound, CompoundAnd::Present) || count >= DEFAULT_MIN_CONTAINS_ASSERTS
            }
            Self::Explicit(limit) => count >= limit,
        }
    }
}

#[derive(Debug)]
pub(super) struct ContainsChainConfig {
    threshold: ContainsThreshold,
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
    let threshold = match opts.min_asserts {
        None => ContainsThreshold::Default,
        Some(0) => {
            return Err(KibanError::out_of_range(
                format!("{NO_CONTAINS_CHAIN_ASSERT_RULE}.min_asserts"),
                0usize,
                "must be at least 1",
            ));
        }
        Some(limit) => ContainsThreshold::Explicit(limit),
    };
    let excluded_globs = compile_fixture_support_globs(&opts.fixture_support_globs)?;
    Ok(Some(ContainsChainConfig {
        threshold,
        excluded_globs,
    }))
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
    let mut max_and_operands = 0usize;
    let mut compound = CompoundAnd::Absent;
    let mut cursor = body.walk();
    for stmt in body.named_children(&mut cursor) {
        let Some(mac) = direct_macro_invocation(stmt) else {
            continue;
        };
        let summary = analyze_assert_contains(mac, source);
        if summary.max_and_operands >= 2 {
            compound = CompoundAnd::Present;
            max_and_operands = max_and_operands.max(summary.max_and_operands);
        }
        count += usize::from(summary.calls > 0);
    }

    if config.threshold.is_violation(count, compound) {
        let reported = count.max(max_and_operands);
        out.push(Diagnostic {
            rule_id: NO_CONTAINS_CHAIN_ASSERT_RULE.to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: format!(
                "test function has {reported} assert!(...contains(...)) checks instead of a snapshot or full-output assertion"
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

#[derive(Clone, Copy)]
enum CommaBoundary {
    StopAtTopLevel,
    Continue,
}

#[derive(Default, Clone, Copy)]
struct AssertContainsSummary {
    calls: usize,
    max_and_operands: usize,
}

#[derive(Default, Clone, Copy)]
struct TokenScanState {
    angle_depth: usize,
    in_closure_params: bool,
}

impl TokenScanState {
    const fn at_top_level(self) -> bool {
        self.angle_depth == 0 && !self.in_closure_params
    }

    fn observe(&mut self, children: &[Node<'_>], idx: usize, text: Option<&str>, source: &[u8]) {
        match text {
            Some("<") if self.angle_depth > 0 || prev_token_is(children, idx, source, "::") => {
                self.angle_depth += 1;
            }
            Some(">") if self.angle_depth > 0 => {
                self.angle_depth -= 1;
            }
            Some(">>") if self.angle_depth > 0 => {
                self.angle_depth = self.angle_depth.saturating_sub(2);
            }
            Some("|") if self.angle_depth == 0 => {
                self.in_closure_params =
                    !self.in_closure_params && starts_closure_params(children, idx, source);
            }
            _ => {}
        }
    }
}

enum TokenStep<'a> {
    Stop,
    TopLevelAnd,
    TopLevelOr,
    Recurse { node: Node<'a>, grouping: bool },
    ContainsArgs(Node<'a>),
    Skip,
}

fn prev_token_is(children: &[Node<'_>], idx: usize, source: &[u8], expected: &str) -> bool {
    idx.checked_sub(1)
        .and_then(|prev| children.get(prev))
        .and_then(|node| node.utf8_text(source).ok())
        == Some(expected)
}

fn starts_closure_params(children: &[Node<'_>], idx: usize, source: &[u8]) -> bool {
    let Some(prev) = idx.checked_sub(1).and_then(|p| children.get(p)) else {
        return true;
    };
    match prev.kind() {
        "token_tree"
        | "integer_literal"
        | "float_literal"
        | "char_literal"
        | "byte_literal"
        | "string_literal"
        | "raw_string_literal"
        | "byte_string_literal"
        | "raw_byte_string_literal"
        | "boolean_literal"
        | "primitive_type"
        | "self"
        | "?" => false,
        "identifier" => matches!(
            prev.utf8_text(source).ok(),
            Some("move" | "async" | "static" | "return" | "in")
        ),
        _ => true,
    }
}

fn analyze_assert_contains(mac: Node<'_>, source: &[u8]) -> AssertContainsSummary {
    let is_assert = mac
        .child_by_field_name("macro")
        .and_then(|name_node| compact_text(name_node, source))
        .is_some_and(|name| {
            matches!(
                name.trim_start_matches("::"),
                "assert" | "std::assert" | "core::assert"
            )
        });
    if !is_assert {
        return AssertContainsSummary::default();
    }
    let mut cursor = mac.walk();
    mac.children(&mut cursor)
        .find(|child| child.kind() == "token_tree")
        .map_or_else(AssertContainsSummary::default, |token_tree| {
            scan_contains_tokens(token_tree, source, CommaBoundary::StopAtTopLevel)
        })
}

fn is_grouping_parens(children: &[Node<'_>], idx: usize, child: Node<'_>, source: &[u8]) -> bool {
    child
        .utf8_text(source)
        .is_ok_and(|raw| raw.starts_with('('))
        && idx
            .checked_sub(1)
            .and_then(|prev| children.get(prev))
            .is_none_or(|prev| {
                !matches!(prev.kind(), "identifier" | "token_tree" | ">" | ">>" | "!")
                    || matches!(
                        prev.utf8_text(source).ok(),
                        Some("if" | "while" | "match" | "return")
                    )
            })
}

fn classify_token_step<'a>(
    children: &[Node<'a>],
    idx: usize,
    child: Node<'a>,
    source: &[u8],
    boundary: CommaBoundary,
    state: &mut TokenScanState,
) -> TokenStep<'a> {
    if child.kind() == "token_tree" {
        return TokenStep::Recurse {
            node: child,
            grouping: state.at_top_level() && is_grouping_parens(children, idx, child, source),
        };
    }
    let text = child.utf8_text(source).ok();
    state.observe(children, idx, text, source);
    let top_level = matches!(boundary, CommaBoundary::StopAtTopLevel) && state.at_top_level();
    match (top_level, text) {
        (true, Some(",")) => TokenStep::Stop,
        (_, Some("&&")) if state.at_top_level() => TokenStep::TopLevelAnd,
        (_, Some("||")) if state.at_top_level() => TokenStep::TopLevelOr,
        _ => match_contains_args(children, idx, child, text, source)
            .map_or(TokenStep::Skip, TokenStep::ContainsArgs),
    }
}

fn match_contains_args<'a>(
    children: &[Node<'a>],
    idx: usize,
    child: Node<'a>,
    text: Option<&str>,
    source: &[u8],
) -> Option<Node<'a>> {
    let is_contains_ident = child.kind() == "identifier"
        && text == Some("contains")
        && prev_token_is(children, idx, source, ".");
    if !is_contains_ident {
        return None;
    }
    children.get(idx + 1).copied().filter(|args| {
        args.kind() == "token_tree" && args.utf8_text(source).is_ok_and(|raw| raw.starts_with('('))
    })
}

fn scan_contains_tokens(
    tree: Node<'_>,
    source: &[u8],
    boundary: CommaBoundary,
) -> AssertContainsSummary {
    let mut cursor = tree.walk();
    let children: Vec<Node<'_>> = tree.children(&mut cursor).collect();
    let mut summary = AssertContainsSummary::default();
    let mut current_operand_calls = 0usize;
    let mut current_or_branch_and_operands = 0usize;
    let mut state = TokenScanState::default();
    let mut idx = 0usize;
    while let Some(&child) = children.get(idx) {
        match classify_token_step(&children, idx, child, source, boundary, &mut state) {
            TokenStep::Stop => break,
            TokenStep::TopLevelAnd => {
                current_or_branch_and_operands += usize::from(current_operand_calls > 0);
                current_operand_calls = 0;
                idx += 1;
            }
            TokenStep::TopLevelOr => {
                current_or_branch_and_operands += usize::from(current_operand_calls > 0);
                summary.max_and_operands =
                    summary.max_and_operands.max(current_or_branch_and_operands);
                current_operand_calls = 0;
                current_or_branch_and_operands = 0;
                idx += 1;
            }
            TokenStep::Recurse { node, grouping } => {
                let nested = scan_contains_tokens(node, source, CommaBoundary::Continue);
                summary.calls += nested.calls;
                current_operand_calls += nested.calls;
                if grouping {
                    summary.max_and_operands =
                        summary.max_and_operands.max(nested.max_and_operands);
                }
                idx += 1;
            }
            TokenStep::ContainsArgs(args) => {
                let added = usize::from(!is_ansi_escape_args(args, source));
                summary.calls += added;
                current_operand_calls += added;
                idx += 2;
            }
            TokenStep::Skip => idx += 1,
        }
    }
    current_or_branch_and_operands += usize::from(current_operand_calls > 0);
    summary.max_and_operands = summary.max_and_operands.max(current_or_branch_and_operands);
    summary
}

fn is_ansi_escape_args(args: Node<'_>, source: &[u8]) -> bool {
    let Some(inner) = args
        .utf8_text(source)
        .ok()
        .and_then(|raw| raw.trim().strip_prefix('(')?.strip_suffix(')'))
        .map(str::trim)
    else {
        return false;
    };
    let unref = inner.strip_prefix('&').unwrap_or(inner).trim_start();
    let lowered = unref.to_ascii_lowercase();
    unref == "ESC"
        || lowered == "0x1b"
        || is_ansi_quoted_escape(lowered.strip_prefix('b').unwrap_or(&lowered))
}

fn is_ansi_quoted_escape(literal: &str) -> bool {
    ['\'', '"'].into_iter().any(|quote| {
        literal
            .strip_prefix(quote)
            .and_then(|text| text.strip_suffix(quote))
            .and_then(|text| {
                text.strip_prefix(r"\x1b")
                    .or_else(|| text.strip_prefix(r"\u{1b}"))
            })
            .is_some_and(|rest| rest.is_empty() || is_pure_csi_tail(rest))
    })
}

fn is_pure_csi_tail(rest: &str) -> bool {
    let Some(after_bracket) = rest.strip_prefix('[') else {
        return false;
    };
    after_bracket.is_empty()
        || after_bracket
            .strip_suffix(|ch: char| ch.is_ascii_alphabetic())
            .is_some_and(|params| {
                params
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b';' | b'?'))
            })
}
