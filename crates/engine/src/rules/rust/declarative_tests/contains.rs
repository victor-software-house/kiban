//! Token scanner for `rust/no-contains-chain-assert` checks.

use kiban_syntax::Node;

use crate::rules::rust::hygiene::compact_text;

#[derive(Clone, Copy)]
enum CommaBoundary {
    StopAtTopLevel,
    Continue,
}

#[derive(Default, Clone, Copy)]
pub(super) struct AssertContainsSummary {
    pub(super) calls: usize,
    pub(super) max_and_operands: usize,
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

pub(super) fn analyze_assert_contains(mac: Node<'_>, source: &[u8]) -> AssertContainsSummary {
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
