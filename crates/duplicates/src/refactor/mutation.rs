//! Syntax-tree mutation checks for output bindings and `&mut` captures.

use kiban_syntax::{Node, Parser, Tree, lang::Language};

use super::render::wrap_for_parse;

/// How a variable is mutated inside a code slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum MutationShape {
    /// Only read (no assignments or mutating calls).
    ReadOnly,
    /// Mutated through method calls, index writes, or field writes.
    MethodOrIndex,
    /// Passed as an explicit `&mut var` borrow in Rust.
    MutRefBorrow,
    /// Directly reassigned (`x = ...`, `x += ...`, `x++`, or destructuring
    /// target).
    DirectAssign,
}

const READ_ONLY_RUST_METHODS: &[&str] = &[
    "len",
    "is_empty",
    "capacity",
    "iter",
    "into_iter",
    "get",
    "first",
    "last",
    "clone",
    "contains",
    "contains_key",
    "as_slice",
    "as_str",
    "as_bytes",
    "as_ref",
    "as_secs",
    "as_millis",
    "as_nanos",
    "display",
    "to_vec",
    "to_owned",
    "to_string",
    "starts_with",
    "ends_with",
    "chars",
    "bytes",
    "lines",
    "split",
    "trim",
    "keys",
    "values",
    "count",
    "max",
    "min",
    "abs",
    "copied",
    "cloned",
    "eq",
    "cmp",
    "hash",
    "fmt",
    "deref",
    "join",
    "concat",
    "binary_search",
    "binary_search_by",
    "binary_search_by_key",
    "windows",
    "chunks",
    "chunks_exact",
    "is_some",
    "is_none",
    "is_ok",
    "is_err",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
];

/// Returns `true` when `var_name` is mutated anywhere inside `source`.
pub(super) fn is_mutated_in_code(lang: Language, var_name: &str, source: &str) -> bool {
    !matches!(
        classify_var_mutation(lang, var_name, source),
        MutationShape::ReadOnly
    )
}

/// Checks how `var_name` changes inside `source` using the Tree-sitter AST.
pub(super) fn classify_var_mutation(lang: Language, var_name: &str, source: &str) -> MutationShape {
    let Some((tree, bytes, range_start, range_end)) = parse_slice_for_ident(lang, var_name, source)
    else {
        return MutationShape::ReadOnly;
    };
    let mut best = MutationShape::ReadOnly;
    let mut cursor = tree.root_node().walk();
    loop {
        let node = cursor.node();
        if node.start_byte() >= range_start && node.end_byte() <= range_end {
            let found = classify_node_mutation(lang, node, bytes.as_slice(), var_name);
            if found > best {
                best = found;
                if best == MutationShape::DirectAssign {
                    return best;
                }
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return best;
            }
        }
    }
}

/// Returns `true` when every variable reference to `var_name` in Rust `source`
/// is a `.` or `[` receiver so `&mut T` keeps valid Rust syntax.
pub(super) fn rust_ident_safe_as_mut_ref(var_name: &str, source: &str) -> bool {
    let Some((tree, bytes, range_start, range_end)) =
        parse_slice_for_ident(Language::Rust, var_name, source)
    else {
        return false;
    };
    let mut saw_any = false;
    let mut cursor = tree.root_node().walk();
    loop {
        let node = cursor.node();
        if node.start_byte() >= range_start
            && node.end_byte() <= range_end
            && ident_matches(node, &bytes, var_name)
            && is_rust_value_ident(node)
        {
            saw_any = true;
            if !is_rust_dot_or_index_receiver(node) {
                return false;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return saw_any;
            }
        }
    }
}

fn parse_slice_for_ident(
    lang: Language,
    var_name: &str,
    source: &str,
) -> Option<(Tree, Vec<u8>, usize, usize)> {
    if var_name.is_empty() || source.trim().is_empty() {
        return None;
    }
    let grammar = lang.try_grammar()?;
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;
    let wrapped = wrap_for_parse(lang, source);
    let tree = parser.parse(&wrapped.code, None)?;
    Some((tree, wrapped.code.into_bytes(), wrapped.start, wrapped.end))
}

fn classify_node_mutation(
    lang: Language,
    node: Node<'_>,
    bytes: &[u8],
    var_name: &str,
) -> MutationShape {
    match lang {
        Language::Rust => classify_rust_node(node, bytes, var_name),
        Language::Go => classify_go_node(node, bytes, var_name),
        Language::TypeScript | Language::Tsx => classify_ts_node(node, bytes, var_name),
        Language::Luau => classify_luau_node(node, bytes, var_name),
        Language::Python
        | Language::Swift
        | Language::Nix
        | Language::Bash
        | Language::Toml
        | Language::Yaml => MutationShape::ReadOnly,
    }
}

fn classify_rust_node(node: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
    match node.kind() {
        "assignment_expression" | "compound_assignment_expr" => {
            let Some(left) = node.child_by_field_name("left") else {
                return MutationShape::ReadOnly;
            };
            if rust_lhs_rebinds_ident(left, bytes, var_name) {
                MutationShape::DirectAssign
            } else if rust_place_root_ident(left, bytes) == Some(var_name) {
                MutationShape::MethodOrIndex
            } else {
                MutationShape::ReadOnly
            }
        }
        "reference_expression" if has_mutable_specifier(node) => {
            let Some(val) = node.child_by_field_name("value") else {
                return MutationShape::ReadOnly;
            };
            if ident_matches(val, bytes, var_name) {
                MutationShape::MutRefBorrow
            } else if rust_place_root_ident(val, bytes) == Some(var_name) {
                MutationShape::MethodOrIndex
            } else {
                MutationShape::ReadOnly
            }
        }
        "call_expression" => {
            let Some(raw_fn) = node.child_by_field_name("function") else {
                return MutationShape::ReadOnly;
            };
            let target = if raw_fn.kind() == "generic_function" {
                raw_fn.child_by_field_name("function").unwrap_or(raw_fn)
            } else {
                raw_fn
            };
            if target.kind() == "field_expression"
                && let Some(method) = target
                    .child_by_field_name("field")
                    .and_then(|f| f.utf8_text(bytes).ok())
                && !READ_ONLY_RUST_METHODS.contains(&method.trim())
                && let Some(recv) = target.child_by_field_name("value")
                && (ident_matches(recv, bytes, var_name)
                    || rust_place_root_ident(recv, bytes) == Some(var_name))
            {
                MutationShape::MethodOrIndex
            } else {
                MutationShape::ReadOnly
            }
        }
        "macro_invocation" => classify_rust_macro_invocation(node, bytes, var_name),
        _ => MutationShape::ReadOnly,
    }
}

fn classify_rust_macro_invocation(node: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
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

fn classify_go_node(node: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
    match node.kind() {
        "assignment_statement" => node
            .child_by_field_name("left")
            .map_or(MutationShape::ReadOnly, |left| {
                classify_go_lhs_list(left, bytes, var_name)
            }),
        "range_clause" if go_range_uses_plain_assign(node, bytes) => node
            .child_by_field_name("left")
            .map_or(MutationShape::ReadOnly, |left| {
                classify_go_lhs_list(left, bytes, var_name)
            }),
        "inc_statement" | "dec_statement" => {
            node.named_child(0).map_or(MutationShape::ReadOnly, |op| {
                classify_go_lhs_expr(op, bytes, var_name)
            })
        }
        _ => MutationShape::ReadOnly,
    }
}

fn classify_go_lhs_list(left: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
    let direct = classify_go_lhs_expr(left, bytes, var_name);
    let mut walk = left.walk();
    left.named_children(&mut walk)
        .map(|child| classify_go_lhs_expr(child, bytes, var_name))
        .fold(direct, Ord::max)
}

fn classify_go_lhs_expr(expr: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
    if ident_matches(expr, bytes, var_name) {
        MutationShape::DirectAssign
    } else if go_place_root_ident(expr, bytes) == Some(var_name) {
        MutationShape::MethodOrIndex
    } else {
        MutationShape::ReadOnly
    }
}

fn go_place_root_ident<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    let mut cur = node;
    let mut unwrapped = false;
    loop {
        match cur.kind() {
            "selector_expression" | "index_expression" | "unary_expression" => {
                unwrapped = true;
                cur = cur.child_by_field_name("operand")?;
            }
            "parenthesized_expression" => {
                unwrapped = true;
                cur = cur.named_child(0)?;
            }
            "identifier" if unwrapped => return cur.utf8_text(bytes).ok().map(str::trim),
            _ => return None,
        }
    }
}

fn classify_ts_node(node: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
    match node.kind() {
        "assignment_expression" | "augmented_assignment_expression"
            if node
                .child_by_field_name("left")
                .is_some_and(|left| ts_lhs_assigns_ident(left, bytes, var_name)) =>
        {
            MutationShape::DirectAssign
        }
        "update_expression"
            if node
                .child_by_field_name("argument")
                .is_some_and(|arg| ident_matches(arg, bytes, var_name)) =>
        {
            MutationShape::DirectAssign
        }
        _ => MutationShape::ReadOnly,
    }
}

fn classify_luau_node(node: Node<'_>, bytes: &[u8], var_name: &str) -> MutationShape {
    let is_assign = match node.kind() {
        "update_statement" => true,
        "assignment_statement" => node
            .parent()
            .is_none_or(|parent| parent.kind() != "variable_declaration"),
        _ => false,
    };
    let hits = is_assign && {
        let mut walk = node.walk();
        node.named_children(&mut walk)
            .find(|child| child.kind() == "variable_list")
            .is_some_and(|var_list| {
                let mut nc = var_list.walk();
                var_list
                    .children_by_field_name("name", &mut nc)
                    .any(|target| ident_matches(target, bytes, var_name))
            })
    };
    if hits { MutationShape::DirectAssign } else { MutationShape::ReadOnly }
}

fn rust_lhs_rebinds_ident(node: Node<'_>, bytes: &[u8], var_name: &str) -> bool {
    match node.kind() {
        "identifier" | "shorthand_field_identifier" => node
            .utf8_text(bytes)
            .is_ok_and(|text| text.trim() == var_name),
        "parenthesized_expression" | "tuple_expression" | "slice_pattern" | "tuple_pattern" => {
            let mut walk = node.walk();
            node.named_children(&mut walk)
                .any(|child| rust_lhs_rebinds_ident(child, bytes, var_name))
        }
        "struct_pattern" => {
            let mut walk = node.walk();
            node.named_children(&mut walk).any(|child| {
                child.kind() == "field_pattern"
                    && child
                        .child_by_field_name("pattern")
                        .or_else(|| child.child_by_field_name("name"))
                        .is_some_and(|pat| rust_lhs_rebinds_ident(pat, bytes, var_name))
            })
        }
        _ => false,
    }
}

fn rust_place_root_ident<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    let mut cur = node;
    let mut unwrapped = false;
    loop {
        match cur.kind() {
            "field_expression" => {
                unwrapped = true;
                cur = cur.child_by_field_name("value")?;
            }
            "index_expression" => {
                unwrapped = true;
                cur = cur.named_child(0)?;
            }
            "unary_expression" | "parenthesized_expression" => {
                unwrapped = true;
                cur = cur
                    .child_by_field_name("value")
                    .or_else(|| cur.named_child(0))?;
            }
            "identifier" if unwrapped => return cur.utf8_text(bytes).ok().map(str::trim),
            _ => return None,
        }
    }
}

pub(super) fn has_mutable_specifier(node: Node<'_>) -> bool {
    let mut walk = node.walk();
    node.named_children(&mut walk)
        .any(|child| child.kind() == "mutable_specifier")
}

fn go_range_uses_plain_assign(range_node: Node<'_>, bytes: &[u8]) -> bool {
    let mut walk = range_node.walk();
    range_node
        .children(&mut walk)
        .any(|child| !child.is_named() && child.utf8_text(bytes).ok() == Some("="))
}

fn ts_lhs_assigns_ident(node: Node<'_>, bytes: &[u8], var_name: &str) -> bool {
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => node
            .utf8_text(bytes)
            .is_ok_and(|text| text.trim() == var_name),
        "parenthesized_expression" | "array_pattern" | "object_pattern" | "rest_pattern" => {
            let mut walk = node.walk();
            node.named_children(&mut walk)
                .any(|child| ts_lhs_assigns_ident(child, bytes, var_name))
        }
        "assignment_pattern" | "object_assignment_pattern" => node
            .child_by_field_name("left")
            .is_some_and(|left| ts_lhs_assigns_ident(left, bytes, var_name)),
        "pair_pattern" => node
            .child_by_field_name("value")
            .is_some_and(|val| ts_lhs_assigns_ident(val, bytes, var_name)),
        _ => false,
    }
}

fn ident_matches(node: Node<'_>, bytes: &[u8], var_name: &str) -> bool {
    node.kind() == "identifier"
        && node
            .utf8_text(bytes)
            .is_ok_and(|text| text.trim() == var_name)
}

fn is_rust_value_ident(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return true;
    };
    match parent.kind() {
        "field_expression" => parent
            .child_by_field_name("field")
            .is_none_or(|field| field.id() != node.id()),
        "field_initializer" => parent
            .child_by_field_name("field")
            .is_none_or(|field| field.id() != node.id()),
        "scoped_identifier" => false,
        _ => true,
    }
}

fn is_rust_dot_or_index_receiver(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        "field_expression" => parent
            .child_by_field_name("value")
            .is_some_and(|val| val.id() == node.id()),
        "index_expression" => parent
            .named_child(0)
            .is_some_and(|val| val.id() == node.id()),
        _ => false,
    }
}
