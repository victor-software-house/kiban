//! Checks for Rust macro token trees and write targets.

use kiban_syntax::Node;

use super::{MutationShape, READ_ONLY_RUST_METHODS, ident_matches};

pub(super) fn classify_rust_macro_invocation(
    node: Node<'_>,
    bytes: &[u8],
    var_name: &str,
) -> MutationShape {
    let mut walk = node.walk();
    let Some(tt) = node
        .named_children(&mut walk)
        .find(|child| child.kind() == "token_tree")
    else {
        return MutationShape::ReadOnly;
    };
    let macro_leaf = node
        .child_by_field_name("macro")
        .and_then(|m| m.utf8_text(bytes).ok())
        .and_then(|text| text.rsplit("::").next())
        .map(str::trim);
    let first_arg = if matches!(macro_leaf, Some("write" | "writeln")) {
        classify_rust_write_macro_first_arg(tt, bytes, var_name)
    } else {
        MutationShape::ReadOnly
    };
    let arg_mode = macro_named_arg_mode(macro_leaf);
    first_arg.max(classify_rust_token_tree(tt, bytes, var_name, arg_mode))
}

fn macro_named_arg_mode(macro_leaf: Option<&str>) -> MacroNamedArgMode {
    match macro_leaf {
        Some("trace" | "debug" | "info" | "warn" | "error" | "event" | "span") => {
            MacroNamedArgMode::PlainAndDotted
        }
        Some(name) if name.ends_with("_span") => MacroNamedArgMode::PlainAndDotted,
        Some(
            "format" | "format_args" | "print" | "println" | "eprint" | "eprintln" | "write"
            | "writeln" | "panic" | "todo" | "unimplemented" | "unreachable" | "assert"
            | "assert_eq" | "assert_ne" | "debug_assert" | "debug_assert_eq" | "debug_assert_ne",
        ) => MacroNamedArgMode::PlainOnly,
        Some(_) | None => MacroNamedArgMode::Disallowed,
    }
}

fn nested_macro_leaf<'a>(children: &[Node<'_>], tt_idx: usize, bytes: &'a [u8]) -> Option<&'a str> {
    let mut rev = children
        .get(..tt_idx)?
        .iter()
        .rev()
        .filter(|n| !matches!(n.kind(), "line_comment" | "block_comment"));
    let bang = rev.next()?;
    if !bang.utf8_text(bytes).is_ok_and(|t| t.trim() == "!") {
        return None;
    }
    let ident = rev.next()?;
    (ident.kind() == "identifier")
        .then(|| ident.utf8_text(bytes).ok().map(str::trim))
        .flatten()
}

fn classify_rust_write_macro_first_arg(
    tt: Node<'_>,
    bytes: &[u8],
    var_name: &str,
) -> MutationShape {
    let mut walk = tt.walk();
    let args: Vec<Node<'_>> = tt
        .children(&mut walk)
        .skip(1)
        .take_while(|child| {
            !child
                .utf8_text(bytes)
                .is_ok_and(|t| matches!(t.trim(), "," | ")" | "]" | "}"))
        })
        .collect();
    match args.as_slice() {
        [amp, mut_kw, target, rest @ ..]
            if amp.utf8_text(bytes).is_ok_and(|t| t.trim() == "&")
                && mut_kw.kind() == "mutable_specifier"
                && ident_matches(*target, bytes, var_name) =>
        {
            if rest.first().is_some_and(|tok| {
                tok.utf8_text(bytes)
                    .is_ok_and(|t| matches!(t.trim(), "." | "["))
            }) {
                MutationShape::MethodOrIndex
            } else {
                MutationShape::MutRefBorrow
            }
        }
        [target, ..] if ident_matches(*target, bytes, var_name) => MutationShape::MethodOrIndex,
        _ => MutationShape::ReadOnly,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MacroNamedArgMode {
    Disallowed,
    PlainOnly,
    PlainAndDotted,
}

fn classify_rust_token_tree(
    tt: Node<'_>,
    bytes: &[u8],
    var_name: &str,
    arg_mode: MacroNamedArgMode,
) -> MutationShape {
    let mut walk = tt.walk();
    let children: Vec<Node<'_>> = tt.children(&mut walk).collect();
    let mut best = MutationShape::ReadOnly;
    for (idx, child) in children.iter().enumerate() {
        if child.kind() == "token_tree" {
            let nested_leaf = nested_macro_leaf(&children, idx, bytes);
            if matches!(nested_leaf, Some("write" | "writeln")) {
                best = best.max(classify_rust_write_macro_first_arg(*child, bytes, var_name));
            }
            best = best.max(classify_rust_token_tree(
                *child,
                bytes,
                var_name,
                macro_named_arg_mode(nested_leaf),
            ));
            continue;
        }
        if child.utf8_text(bytes).is_ok_and(|t| t.trim() == "&")
            && children
                .get(idx + 1)
                .is_some_and(|n| n.kind() == "mutable_specifier")
            && children
                .get(idx + 2)
                .is_some_and(|n| ident_matches(*n, bytes, var_name))
        {
            let shape = if children.get(idx + 3).is_some_and(|n| {
                n.utf8_text(bytes)
                    .is_ok_and(|t| matches!(t.trim(), "." | "["))
            }) {
                MutationShape::MethodOrIndex
            } else {
                MutationShape::MutRefBorrow
            };
            best = best.max(shape);
        }
        let prev_text = idx
            .checked_sub(1)
            .and_then(|p| children.get(p))
            .and_then(|n| n.utf8_text(bytes).ok())
            .map(str::trim);
        let prev_is_member = matches!(prev_text, Some("." | "::"));
        if !prev_is_member && ident_matches(*child, bytes, var_name) {
            let next_text = children
                .get(idx + 1)
                .and_then(|n| n.utf8_text(bytes).ok())
                .map(str::trim);
            let is_named_arg_eq = arg_mode != MacroNamedArgMode::Disallowed
                && next_text == Some("=")
                && matches!(prev_text, Some("(" | ","));
            let is_assign = matches!(
                next_text,
                Some("=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=")
            ) && !is_named_arg_eq;
            if is_assign {
                return MutationShape::DirectAssign;
            }
            let place_assign = if arg_mode == MacroNamedArgMode::PlainAndDotted
                && matches!(prev_text, Some("(" | ","))
            {
                MacroPlaceAssign::NamedArgOnly
            } else {
                MacroPlaceAssign::Allowed
            };
            if token_tree_place_calls_mut_method(&children, idx + 1, bytes, place_assign) {
                best = best.max(MutationShape::MethodOrIndex);
            }
        }
    }
    best
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MacroPlaceAssign {
    Allowed,
    NamedArgOnly,
}

fn token_tree_place_calls_mut_method(
    children: &[Node<'_>],
    start_idx: usize,
    bytes: &[u8],
    place_assign: MacroPlaceAssign,
) -> bool {
    let mut cur = start_idx;
    let mut saw_place_only_segment = false;
    while let Some(tok) = children.get(cur) {
        let text = tok.utf8_text(bytes).ok().map(str::trim);
        match text {
            Some(t) if tok.kind() == "token_tree" && t.starts_with('[') => {
                saw_place_only_segment = true;
                cur += 1;
            }
            Some("=") if cur > start_idx => {
                return saw_place_only_segment || place_assign == MacroPlaceAssign::Allowed;
            }
            Some("+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=")
                if cur > start_idx =>
            {
                return true;
            }
            Some(".") => match children
                .get(cur + 1)
                .filter(|n| matches!(n.kind(), "identifier" | "integer_literal" | "float_literal"))
            {
                Some(member) => {
                    if member.kind() != "identifier" {
                        saw_place_only_segment = true;
                    }
                    let after = skip_token_tree_turbofish(children, cur + 2, bytes);
                    let is_call = children.get(after).is_some_and(|call_tt| {
                        call_tt.kind() == "token_tree"
                            && call_tt
                                .utf8_text(bytes)
                                .is_ok_and(|t| t.trim_start().starts_with('('))
                    });
                    if is_call {
                        return member
                            .utf8_text(bytes)
                            .is_ok_and(|name| !READ_ONLY_RUST_METHODS.contains(&name.trim()));
                    }
                    cur += 2;
                }
                None => return false,
            },
            _ => return false,
        }
    }
    false
}

fn skip_token_tree_turbofish(children: &[Node<'_>], start_idx: usize, bytes: &[u8]) -> usize {
    let mut after = start_idx;
    if children
        .get(after)
        .is_some_and(|n| n.utf8_text(bytes).is_ok_and(|t| t.trim() == "::"))
        && children
            .get(after + 1)
            .is_some_and(|n| n.utf8_text(bytes).is_ok_and(|t| t.trim() == "<"))
    {
        let mut depth = 0usize;
        after += 1;
        while let Some(tok) = children.get(after) {
            match tok.utf8_text(bytes).ok().map(str::trim) {
                Some("<") => depth += 1,
                Some(close @ (">" | ">>")) => {
                    depth = depth.saturating_sub(close.len());
                    if depth == 0 {
                        after += 1;
                        break;
                    }
                }
                _ => {}
            }
            after += 1;
        }
    }
    after
}
