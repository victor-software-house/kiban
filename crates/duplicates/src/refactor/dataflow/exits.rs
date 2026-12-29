//! AST-aware control-flow exit classification and six-way Rust return shape
//! selection.

use std::collections::BTreeSet;

use kiban_syntax::{Node, Parser, lang::Language};
use serde::{Deserialize, Serialize};

use super::{OutputPresence, contains_ident};
use crate::refactor::render::wrap_for_parse;

/// Six-way Rust return shape selected during exit synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RustReturnShape {
    /// Normal value return `T`.
    #[serde(rename = "VALUE")]
    Plain,
    /// Single early-exit boolean flag `bool`.
    Bool,
    /// Early return/break with no payload (`ControlFlow` / `Option<()>`).
    OptionControlFlow,
    /// Early return carrying a value (`Option<T>`).
    #[serde(rename = "OPTION_VALUE")]
    OptionOutput,
    /// Explicit `Result<T, E>` return.
    Result,
    /// Propagating `?` operator with no final value (`Result<(), E>`).
    TryOperator,
}

/// Minimal synthesized control-flow exit plan for an extracted block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitPlan {
    /// Selected control-flow discriminator (`void`, `bool`, `ctrl_switch`, or
    /// `value`).
    pub discriminator: String,
    /// Six-way Rust return shape when extracting Rust code.
    pub rust_return: Option<RustReturnShape>,
    /// True when Go-style early error elision applies (`if err != nil`).
    pub early_error_elision: bool,
    /// Free jump labels or targets (`break`, `continue`, `return`) found.
    pub jump_targets: Vec<String>,
}

#[derive(Clone, Copy, Default)]
struct ExitFlags(u8);

impl ExitFlags {
    const RETURN_VAL: u8 = 1 << 0;
    const BARE_RETURN: u8 = 1 << 1;
    const TRY_OP: u8 = 1 << 2;
    const ERR_CHECK: u8 = 1 << 3;
    const ERR_CTOR: u8 = 1 << 4;

    const fn set(&mut self, bit: u8) {
        self.0 |= bit;
    }

    const fn has(self, bit: u8) -> bool {
        (self.0 & bit) != 0
    }
}

#[derive(Clone, Copy, Default)]
struct ExitDepth {
    loops: usize,
    breaks: usize,
    fns: usize,
}

struct ExitScan {
    lang: Language,
    jumps: BTreeSet<String>,
    flags: ExitFlags,
    declared_labels: Vec<String>,
}

/// Classifies non-local exits inside `region_source` and selects the smallest
/// valid exit representation for `lang`.
#[must_use]
pub fn synthesize_exits(
    lang: Language,
    region_source: &str,
    output_presence: OutputPresence,
) -> ExitPlan {
    let scan = scan_exits_ast(lang, region_source)
        .unwrap_or_else(|| scan_exits_lines(lang, region_source));
    let has_output_value = matches!(output_presence, OutputPresence::Produced);
    let has_try_op = scan.flags.has(ExitFlags::TRY_OP);
    let has_return_val = scan.flags.has(ExitFlags::RETURN_VAL);
    let has_bare_return = scan.flags.has(ExitFlags::BARE_RETURN);
    let has_err_ctor = scan.flags.has(ExitFlags::ERR_CTOR);
    let has_err_check = scan.flags.has(ExitFlags::ERR_CHECK);
    let jump_targets: Vec<String> = scan.jumps.into_iter().collect();

    let rust_return = (lang == Language::Rust).then_some(
        match (has_try_op, has_output_value, has_return_val, has_err_ctor) {
            (true, false, false, _) => RustReturnShape::TryOperator,
            (true, _, _, _) | (_, _, _, true) => RustReturnShape::Result,
            (false, true, true, false) => RustReturnShape::OptionOutput,
            (false, _, _, false) if jump_targets.len() > 1 => RustReturnShape::OptionControlFlow,
            (false, _, _, false) if has_bare_return || !jump_targets.is_empty() => {
                RustReturnShape::Bool
            }
            (false, _, _, false) => RustReturnShape::Plain,
        },
    );

    let discriminator = match (
        jump_targets.len(),
        has_return_val,
        has_output_value || has_try_op,
    ) {
        (2.., _, _) => "ctrl_switch",
        (1, false, _) => "bool",
        (_, true, _) | (_, _, true) => "value",
        _ => "void",
    }
    .to_owned();

    ExitPlan {
        discriminator,
        rust_return,
        early_error_elision: has_err_check,
        jump_targets,
    }
}

fn scan_exits_ast(lang: Language, region_source: &str) -> Option<ExitScan> {
    let grammar = lang.try_grammar()?;
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;
    let wrapped = wrap_for_parse(lang, region_source);
    let tree = parser.parse(&wrapped.code, None)?;
    let mut scan = ExitScan {
        lang,
        jumps: BTreeSet::new(),
        flags: ExitFlags::default(),
        declared_labels: Vec::new(),
    };
    walk_exit_node(
        tree.root_node(),
        wrapped.code.as_bytes(),
        (wrapped.start, wrapped.end),
        ExitDepth::default(),
        &mut scan,
    );
    Some(scan)
}

fn walk_exit_node(
    node: Node<'_>,
    source: &[u8],
    (range_start, range_end): (usize, usize),
    depth: ExitDepth,
    scan: &mut ExitScan,
) {
    if node.end_byte() <= range_start || node.start_byte() >= range_end {
        return;
    }
    let in_range = node.start_byte() >= range_start && node.end_byte() <= range_end;
    let kind = node.kind();

    if in_range && depth.fns == 0 {
        record_exit_node(node, kind, source, depth, scan);
    }

    let next_depth = if in_range { descend_depth(kind, depth) } else { depth };
    let pushed_label = if in_range { extract_declared_label(node, source) } else { None };
    let has_pushed_label = pushed_label.is_some();
    if let Some(label) = pushed_label {
        scan.declared_labels.push(label);
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_exit_node(child, source, (range_start, range_end), next_depth, scan);
    }
    if has_pushed_label {
        scan.declared_labels.pop();
    }
}

fn record_exit_node(
    node: Node<'_>,
    kind: &str,
    source: &[u8],
    depth: ExitDepth,
    scan: &mut ExitScan,
) {
    match kind {
        "return_expression" | "return_statement" => {
            if has_non_comment_named_child(node) {
                scan.flags.set(ExitFlags::RETURN_VAL);
                scan.jumps.insert("return_value".to_owned());
            } else {
                scan.flags.set(ExitFlags::BARE_RETURN);
                scan.jumps.insert("return".to_owned());
            }
        }
        "break_expression" | "break_statement" => {
            if !is_local_loop_jump(node, source, depth.breaks, &scan.declared_labels) {
                scan.jumps.insert("break".to_owned());
            }
        }
        "continue_expression" | "continue_statement" => {
            if !is_local_loop_jump(node, source, depth.loops, &scan.declared_labels) {
                scan.jumps.insert("continue".to_owned());
            }
        }
        "try_expression" if scan.lang == Language::Rust => {
            scan.flags.set(ExitFlags::TRY_OP);
        }
        "token_tree" if scan.lang == Language::Rust && is_macro_token_tree(node) => {
            scan_rust_macro_token_tree(node, source, depth, scan);
        }
        "call_expression" if scan.lang == Language::Rust && is_rust_err_call(node, source) => {
            scan.flags.set(ExitFlags::ERR_CTOR);
        }
        "binary_expression" if node_text_contains(node, source, "err != nil") => {
            scan.flags.set(ExitFlags::ERR_CHECK);
        }
        _ => {}
    }
}

fn is_macro_token_tree(node: Node<'_>) -> bool {
    let mut cur = node.parent();
    while let Some(parent) = cur {
        match parent.kind() {
            "macro_invocation" => return true,
            "token_tree" => cur = parent.parent(),
            _ => return false,
        }
    }
    false
}

fn scan_rust_macro_token_tree(
    node: Node<'_>,
    source: &[u8],
    depth: ExitDepth,
    scan: &mut ExitScan,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "token_tree" {
            continue;
        }
        match child.utf8_text(source) {
            Ok("?") => scan.flags.set(ExitFlags::TRY_OP),
            Ok("return") => record_macro_return(child, source, scan),
            Ok(jump @ ("break" | "continue")) => {
                let local_depth = if jump == "break" { depth.breaks } else { depth.loops };
                let is_local = extract_macro_jump_label(child, source)
                    .map_or(local_depth > 0, |label| {
                        scan.declared_labels.iter().any(|decl| decl == &label)
                    });
                if !is_local {
                    scan.jumps.insert(jump.to_owned());
                }
            }
            _ => {}
        }
    }
}

fn next_non_comment_sibling(token: Node<'_>) -> Option<Node<'_>> {
    let mut next = token.next_sibling();
    while let Some(sibling) = next {
        if !matches!(sibling.kind(), "line_comment" | "block_comment") {
            return Some(sibling);
        }
        next = sibling.next_sibling();
    }
    None
}

fn extract_macro_jump_label(token: Node<'_>, source: &[u8]) -> Option<String> {
    let next = next_non_comment_sibling(token)?;
    let rest = next.utf8_text(source).ok()?.trim().strip_prefix('\'')?;
    let name = if rest.is_empty() {
        next_non_comment_sibling(next)?
            .utf8_text(source)
            .ok()?
            .trim()
    } else {
        rest
    };
    let is_ident = !name.is_empty()
        && !name.ends_with('\'')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    is_ident.then(|| name.to_owned())
}

fn record_macro_return(token: Node<'_>, source: &[u8], scan: &mut ExitScan) {
    let is_bare = next_non_comment_sibling(token)
        .and_then(|sibling| sibling.utf8_text(source).ok())
        .is_none_or(|text| matches!(text, "," | ";" | ")" | "]" | "}"));
    if is_bare {
        scan.flags.set(ExitFlags::BARE_RETURN);
        scan.jumps.insert("return".to_owned());
    } else {
        scan.flags.set(ExitFlags::RETURN_VAL);
        scan.jumps.insert("return_value".to_owned());
    }
}

fn descend_depth(kind: &str, depth: ExitDepth) -> ExitDepth {
    match kind {
        "for_expression" | "while_expression" | "loop_expression" | "for_statement"
        | "for_in_statement" | "while_statement" | "do_statement" | "repeat_statement" => {
            ExitDepth {
                loops: depth.loops + 1,
                breaks: depth.breaks + 1,
                ..depth
            }
        }
        "switch_statement"
        | "expression_switch_statement"
        | "type_switch_statement"
        | "select_statement" => ExitDepth {
            breaks: depth.breaks + 1,
            ..depth
        },
        "closure_expression"
        | "function_item"
        | "function_declaration"
        | "arrow_function"
        | "function_expression"
        | "func_literal"
        | "method_definition" => ExitDepth {
            fns: depth.fns + 1,
            ..depth
        },
        _ => depth,
    }
}

fn is_local_loop_jump(
    node: Node<'_>,
    source: &[u8],
    loop_depth: usize,
    declared_labels: &[String],
) -> bool {
    extract_jump_label(node, source).map_or(loop_depth > 0, |label| {
        declared_labels.iter().any(|decl| decl == &label)
    })
}

fn extract_jump_label(node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            child.kind(),
            "label" | "loop_label" | "lifetime" | "statement_identifier" | "label_name"
        ) && let Some(label) = normalize_label_text(child, source)
        {
            return Some(label);
        }
    }
    None
}

fn extract_declared_label(node: Node<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "labeled_statement" => node
            .child_by_field_name("label")
            .and_then(|lbl| normalize_label_text(lbl, source)),
        "for_expression" | "while_expression" | "loop_expression" | "block" => {
            extract_jump_label(node, source)
        }
        _ => None,
    }
}

fn normalize_label_text(node: Node<'_>, source: &[u8]) -> Option<String> {
    let raw = node.utf8_text(source).ok()?.trim();
    let clean = raw.trim_start_matches('\'').trim_end_matches(':').trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn has_non_comment_named_child(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| !matches!(child.kind(), "comment" | "line_comment" | "block_comment"))
}

fn is_rust_err_call(node: Node<'_>, source: &[u8]) -> bool {
    node.child_by_field_name("function")
        .and_then(|func| func.utf8_text(source).ok())
        .is_some_and(|text| {
            let trimmed = text.trim();
            trimmed == "Err" || trimmed.ends_with("::Err")
        })
}

fn node_text_contains(node: Node<'_>, source: &[u8], needle: &str) -> bool {
    node.utf8_text(source)
        .is_ok_and(|text| text.contains(needle))
}

fn scan_exits_lines(lang: Language, region_source: &str) -> ExitScan {
    let mut scan = ExitScan {
        lang,
        jumps: BTreeSet::new(),
        flags: ExitFlags::default(),
        declared_labels: Vec::new(),
    };
    if region_source.contains("Err(") {
        scan.flags.set(ExitFlags::ERR_CTOR);
    }
    for raw in region_source.lines() {
        let line = raw.trim();
        if line.starts_with("//") || line.starts_with('#') {
            continue;
        }
        if line.contains('?') && lang == Language::Rust {
            scan.flags.set(ExitFlags::TRY_OP);
        }
        if line.contains("err != nil") {
            scan.flags.set(ExitFlags::ERR_CHECK);
        }
        if contains_ident(line, "return")
            && let Some(pos) = line.find("return")
        {
            let rest = line.get(pos + "return".len()..).unwrap_or("");
            let tail = rest.split([';', '}']).next().unwrap_or("").trim();
            if tail.is_empty() {
                scan.flags.set(ExitFlags::BARE_RETURN);
                scan.jumps.insert("return".to_owned());
            } else {
                scan.flags.set(ExitFlags::RETURN_VAL);
                scan.jumps.insert("return_value".to_owned());
            }
        }
        if contains_ident(line, "break") {
            scan.jumps.insert("break".to_owned());
        }
        if contains_ident(line, "continue") {
            scan.jumps.insert("continue".to_owned());
        }
    }
    scan
}
