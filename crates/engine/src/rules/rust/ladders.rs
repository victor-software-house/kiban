//! Native `@std/rust` ladder and branch-chain rules
//! (`rust/if-else-literal-chain`, `rust/no-long-if-else-chain`,
//! `rust/no-collection-push-ladder`, and `rust/no-early-return-ladder`).

use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{Plan, Severity},
};
use kiban_syntax::Node;
use serde::Deserialize;

use super::hygiene::{
    EmptyOptions, compact_text, emit_diag, first_code_child, resolve_rule_config,
};
use crate::checks::{ThresholdPair, ThresholdSpec};

pub(super) const IF_ELSE_LITERAL_CHAIN_RULE: &str = "rust/if-else-literal-chain";
pub(super) const NO_LONG_IF_ELSE_CHAIN_RULE: &str = "rust/no-long-if-else-chain";
pub(super) const NO_COLLECTION_PUSH_LADDER_RULE: &str = "rust/no-collection-push-ladder";
pub(super) const NO_EARLY_RETURN_LADDER_RULE: &str = "rust/no-early-return-ladder";

const DEFAULT_MIN_IF_BRANCHES: usize = 3;
const DEFAULT_MIN_PUSH_CALLS: usize = 4;
const DEFAULT_WARN_EARLY_RETURNS: usize = 2;
const DEFAULT_MIN_EARLY_RETURNS: usize = 3;

const EARLY_RETURN_NOTE: &str = "Express stacked early-return guards declaratively with `match` (including tuple matches), `Option`/`Result` combinators (`.and_then`, `.map`, `.transpose`, `?`), or a focused helper.";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LongIfChainOptions {
    min_branches: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct LongIfChainConfig {
    min_branches: usize,
    severity: Severity,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PushLadderOptions {
    min_calls: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct PushLadderConfig {
    min_calls: usize,
    severity: Severity,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct EarlyReturnOptions {
    min_guards: Option<usize>,
    warn_guards: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct EarlyReturnConfig {
    thresholds: ThresholdPair,
    severity_override: Option<Severity>,
}

/// Compiled native Rust ladder and branch-chain rules.
#[derive(Debug)]
pub(super) struct LadderRules {
    if_else_literal_chain: Option<Severity>,
    no_long_if_else_chain: Option<LongIfChainConfig>,
    no_collection_push_ladder: Option<PushLadderConfig>,
    no_early_return_ladder: Option<EarlyReturnConfig>,
}

impl LadderRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let if_else_literal_chain =
            resolve_rule_config::<EmptyOptions>(plan, IF_ELSE_LITERAL_CHAIN_RULE, Severity::Error)?
                .map(|r| r.severity);

        let no_long_if_else_chain = match resolve_rule_config::<LongIfChainOptions>(
            plan,
            NO_LONG_IF_ELSE_CHAIN_RULE,
            Severity::Warn,
        )? {
            Some(resolved) => {
                let min_branches = resolved
                    .options
                    .min_branches
                    .unwrap_or(DEFAULT_MIN_IF_BRANCHES);
                if min_branches < 2 {
                    return Err(KibanError::out_of_range(
                        format!("{NO_LONG_IF_ELSE_CHAIN_RULE}.min_branches"),
                        min_branches,
                        "must be at least 2",
                    ));
                }
                Some(LongIfChainConfig {
                    min_branches,
                    severity: resolved.severity,
                })
            }
            None => None,
        };

        let no_collection_push_ladder = match resolve_rule_config::<PushLadderOptions>(
            plan,
            NO_COLLECTION_PUSH_LADDER_RULE,
            Severity::Warn,
        )? {
            Some(resolved) => {
                let min_calls = resolved.options.min_calls.unwrap_or(DEFAULT_MIN_PUSH_CALLS);
                if min_calls < 2 {
                    return Err(KibanError::out_of_range(
                        format!("{NO_COLLECTION_PUSH_LADDER_RULE}.min_calls"),
                        min_calls,
                        "must be at least 2",
                    ));
                }
                Some(PushLadderConfig {
                    min_calls,
                    severity: resolved.severity,
                })
            }
            None => None,
        };

        let no_early_return_ladder = match resolve_rule_config::<EarlyReturnOptions>(
            plan,
            NO_EARLY_RETURN_LADDER_RULE,
            Severity::Error,
        )? {
            Some(resolved) => {
                let thresholds = resolve_early_return_thresholds(
                    resolved.options.warn_guards,
                    resolved.options.min_guards,
                )?;
                thresholds.is_enabled().then_some(EarlyReturnConfig {
                    thresholds,
                    severity_override: resolved.severity_override,
                })
            }
            None => None,
        };

        Ok(Self {
            if_else_literal_chain,
            no_long_if_else_chain,
            no_collection_push_ladder,
            no_early_return_ladder,
        })
    }

    pub(super) const fn disabled() -> Self {
        Self {
            if_else_literal_chain: None,
            no_long_if_else_chain: None,
            no_collection_push_ladder: None,
            no_early_return_ladder: None,
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.if_else_literal_chain.is_some()
            || self.no_long_if_else_chain.is_some()
            || self.no_collection_push_ladder.is_some()
            || self.no_early_return_ladder.is_some()
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        match node.kind() {
            "if_expression" => {
                if let Some(severity) = self.if_else_literal_chain {
                    check_if_else_literal_chain(severity, path, node, source, out);
                }
                if let Some(cfg) = self.no_long_if_else_chain {
                    check_no_long_if_else_chain(cfg, path, node, out);
                }
            }
            "block" => {
                if let Some(cfg) = self.no_collection_push_ladder {
                    check_no_collection_push_ladder(cfg, path, node, source, out);
                }
                if let Some(cfg) = self.no_early_return_ladder {
                    check_no_early_return_ladder(cfg, path, node, out);
                }
            }
            _ => {}
        }
    }
}

fn resolve_early_return_thresholds(
    warn: Option<usize>,
    fail: Option<usize>,
) -> Result<ThresholdPair, KibanError> {
    let spec = ThresholdSpec {
        rule: NO_EARLY_RETURN_LADDER_RULE,
        warn_key: "warn_guards",
        fail_key: "min_guards",
        warn,
        fail,
        default_warn: DEFAULT_WARN_EARLY_RETURNS,
        default_fail: DEFAULT_MIN_EARLY_RETURNS,
        upper_bound: None,
    };
    ThresholdPair::resolve(spec)
}

fn check_if_else_literal_chain(
    severity: Severity,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_nested = node
        .parent()
        .is_some_and(|parent| parent.kind() == "else_clause");
    let Some((head_target, next_target)) = (!is_nested)
        .then(|| extract_literal_eq_target(node, source))
        .flatten()
        .zip(
            node.child_by_field_name("alternative")
                .filter(|alt| alt.kind() == "else_clause")
                .and_then(first_code_child)
                .filter(|next| next.kind() == "if_expression")
                .and_then(|next| extract_literal_eq_target(next, source)),
        )
    else {
        return;
    };

    if head_target == next_target {
        emit_diag(
            path,
            node,
            IF_ELSE_LITERAL_CHAIN_RULE,
            severity,
            "replace if/else-if chain comparing against literals with a match expression",
            r#"Rewrite literal equality chains as `match x { "a" => ..., "b" => ..., _ => ... }`."#,
            out,
        );
    }
}

fn extract_literal_eq_target<'a>(if_node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let cond = if_node
        .child_by_field_name("condition")
        .filter(|c| c.kind() == "binary_expression")?;
    let op = cond
        .child_by_field_name("operator")
        .and_then(|o| o.utf8_text(source).ok())?;
    if op.trim() != "==" {
        return None;
    }
    let left = cond.child_by_field_name("left")?;
    let right = cond.child_by_field_name("right")?;
    if is_matchable_literal(right) {
        left.utf8_text(source).ok().map(str::trim)
    } else if is_matchable_literal(left) {
        right.utf8_text(source).ok().map(str::trim)
    } else {
        None
    }
}

fn is_matchable_literal(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "string_literal" | "raw_string_literal" | "char_literal" | "integer_literal"
    )
}

fn check_no_long_if_else_chain(
    cfg: LongIfChainConfig,
    path: &str,
    node: Node<'_>,
    out: &mut Vec<Diagnostic>,
) {
    if node
        .parent()
        .is_some_and(|parent| parent.kind() == "else_clause")
    {
        return;
    }
    let branches = count_if_branches(node);
    if branches >= cfg.min_branches {
        emit_diag(
            path,
            node,
            NO_LONG_IF_ELSE_CHAIN_RULE,
            cfg.severity,
            format!(
                "if/else-if chain has {branches} branches (limit {}); prefer match or helper dispatch",
                cfg.min_branches
            ),
            "Replace long `if` / `else if` chains with `match`, `Option`/`Result` combinators, or a lookup table.",
            out,
        );
    }
}

fn count_if_branches(mut current: Node<'_>) -> usize {
    let mut count = 1usize;
    while let Some(next_if) = current
        .child_by_field_name("alternative")
        .filter(|alt| alt.kind() == "else_clause")
        .and_then(first_code_child)
        .filter(|child| child.kind() == "if_expression")
    {
        count += 1;
        current = next_if;
    }
    count
}

fn check_no_collection_push_ladder(
    cfg: PushLadderConfig,
    path: &str,
    block: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let mut run_receiver: Option<String> = None;
    let mut run_start: Option<Node<'_>> = None;
    let mut run_len = 0usize;

    let mut cursor = block.walk();
    for stmt in block.named_children(&mut cursor) {
        if matches!(stmt.kind(), "line_comment" | "block_comment") {
            continue;
        }
        if let Some(receiver) = push_or_insert_receiver(stmt, source) {
            if run_receiver.as_deref() == Some(receiver.as_str()) {
                run_len += 1;
            } else {
                flush_push_run(cfg, path, run_start, run_len, out);
                run_receiver = Some(receiver);
                run_start = Some(stmt);
                run_len = 1;
            }
        } else {
            flush_push_run(cfg, path, run_start, run_len, out);
            run_receiver = None;
            run_start = None;
            run_len = 0;
        }
    }
    flush_push_run(cfg, path, run_start, run_len, out);
}

fn flush_push_run(
    cfg: PushLadderConfig,
    path: &str,
    run_start: Option<Node<'_>>,
    run_len: usize,
    out: &mut Vec<Diagnostic>,
) {
    if let Some(start) = run_start
        && run_len >= cfg.min_calls
    {
        emit_diag(
            path,
            start,
            NO_COLLECTION_PUSH_LADDER_RULE,
            cfg.severity,
            format!(
                "{run_len} consecutive push/insert calls on one collection (limit {}); build declaratively with from([...]), vec![...], or extend([...])",
                cfg.min_calls
            ),
            "Replace repeated `.push(...)` or `.insert(...)` ladders with collection literals (`vec![...]`, `BTreeMap::from([...])`) or `.extend([...])`.",
            out,
        );
    }
}

fn push_or_insert_receiver(stmt: Node<'_>, source: &[u8]) -> Option<String> {
    let func = (stmt.kind() == "expression_statement")
        .then(|| first_code_child(stmt))
        .flatten()
        .filter(|child| child.kind() == "call_expression")
        .and_then(|call| call.child_by_field_name("function"))
        .filter(|f| f.kind() == "field_expression")?;
    let method = func
        .child_by_field_name("field")
        .filter(|f| f.kind() == "field_identifier")
        .and_then(|f| f.utf8_text(source).ok())?;
    matches!(method.trim(), "push" | "insert")
        .then(|| {
            func.child_by_field_name("value")
                .and_then(|val| compact_text(val, source))
        })
        .flatten()
}

fn check_no_early_return_ladder(
    cfg: EarlyReturnConfig,
    path: &str,
    block: Node<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let mut run_start: Option<Node<'_>> = None;
    let mut run_len = 0usize;
    let mut cursor = block.walk();
    for stmt in block.named_children(&mut cursor) {
        if matches!(stmt.kind(), "line_comment" | "block_comment") {
            continue;
        }
        if is_early_return_guard(stmt) {
            if run_start.is_none() {
                run_start = Some(stmt);
            }
            run_len += 1;
        } else {
            flush_early_return_run(cfg, path, run_start, run_len, out);
            run_start = None;
            run_len = 0;
        }
    }
    flush_early_return_run(cfg, path, run_start, run_len, out);
}

fn flush_early_return_run(
    cfg: EarlyReturnConfig,
    path: &str,
    run_start: Option<Node<'_>>,
    count: usize,
    out: &mut Vec<Diagnostic>,
) {
    let Some(first) = run_start else {
        return;
    };
    if let Some(fail_limit) = cfg.thresholds.fail
        && count >= fail_limit.get()
    {
        let severity = cfg.severity_override.unwrap_or(Severity::Error);
        emit_diag(
            path,
            first,
            NO_EARLY_RETURN_LADDER_RULE,
            severity,
            format!(
                "{count} early-return guards in one block (limit {fail_limit}); prefer match or Option/Result combinators"
            ),
            EARLY_RETURN_NOTE,
            out,
        );
    } else if let Some(warn_limit) = cfg.thresholds.warn
        && count >= warn_limit.get()
    {
        let severity = cfg.severity_override.unwrap_or(Severity::Warn);
        emit_diag(
            path,
            first,
            NO_EARLY_RETURN_LADDER_RULE,
            severity,
            format!(
                "{count} early-return guards in one block (warns at {warn_limit}); consider match or Option/Result combinators"
            ),
            EARLY_RETURN_NOTE,
            out,
        );
    }
}

fn is_early_return_guard(stmt: Node<'_>) -> bool {
    match stmt.kind() {
        "let_declaration" => stmt
            .child_by_field_name("alternative")
            .is_some_and(is_direct_return_block),
        "if_expression" => is_bare_if_early_return(stmt),
        "expression_statement" => first_code_child(stmt).is_some_and(is_bare_if_early_return),
        _ => false,
    }
}

fn is_bare_if_early_return(node: Node<'_>) -> bool {
    node.kind() == "if_expression"
        && node
            .child_by_field_name("alternative")
            .is_none_or(|alt| alt.kind() != "else_clause")
        && node
            .child_by_field_name("consequence")
            .is_some_and(is_direct_return_block)
}

fn is_direct_return_block(node: Node<'_>) -> bool {
    if node.kind() != "block" {
        return false;
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor).any(|child| {
        child.kind() == "return_expression"
            || (child.kind() == "expression_statement"
                && first_code_child(child).is_some_and(|inner| inner.kind() == "return_expression"))
    })
}
