//! Pure Tree-sitter AST helpers shared across native `@std/rust` `bok` checks.

use kiban_syntax::{Node, rust_scope::split_top_level_args};

use crate::rules::rust::hygiene::{compact_text, single_code_child};

/// Kind of `impl` block around a `function_item`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImplContext {
    Free,
    Inherent,
    FromStrTrait,
    OtherTrait,
}

/// Parameter shape used by `bok` method rules.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ParamShape<'a> {
    ReceiverOnly,
    MutReceiverOnly,
    SingleArg { name: &'a str, ty: String },
    MutReceiverAndArg { name: &'a str },
    Other,
}

pub(super) fn preceding_attr_texts<'a>(node: Node<'a>, source: &'a [u8]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut cur = node.prev_sibling();
    while let Some(sib) = cur {
        match sib.kind() {
            "attribute_item" => {
                if let Ok(attr_text) = sib.utf8_text(source) {
                    out.push(attr_text);
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        cur = sib.prev_sibling();
    }
    out
}

pub(super) fn attr_derives_ident(attr: &str, ident: &str) -> bool {
    let mut rest = attr;
    while let Some((_, after)) = rest.split_once("derive(") {
        let body = after.split(')').next().unwrap_or("");
        if has_word(body, ident) {
            return true;
        }
        rest = after;
    }
    false
}

pub(super) fn attr_has_serde_key(attr: &str, keys: &[String]) -> bool {
    let mut rest = attr;
    while let Some((before, after)) = rest.split_once("serde") {
        let before_ok = before.as_bytes().last().is_none_or(|b| !is_ident_byte(*b));
        if before_ok
            && let Some(inner) = after.trim_start().strip_prefix('(')
            && let Some(body) = inner.split(')').next()
            && keys.iter().any(|key| has_word(body, key))
        {
            return true;
        }
        rest = after;
    }
    false
}

fn bok_attr_inner(attr: &str) -> Option<&str> {
    let inner = attr
        .trim()
        .strip_prefix("#[")?
        .strip_suffix(']')?
        .trim()
        .strip_prefix("bok")?
        .trim();
    inner.strip_prefix('(')?.strip_suffix(')')
}

pub(super) fn is_plain_bok_default_attr(attr: &str) -> bool {
    bok_attr_inner(attr).is_some_and(|inner| {
        split_top_level_args(inner)
            .into_iter()
            .any(|part| part == "default")
    })
}

pub(super) fn is_bok_required_attr(attr: &str) -> bool {
    bok_attr_inner(attr).is_some_and(has_bok_required_arg)
}

fn has_bok_required_arg(args: &str) -> bool {
    split_top_level_args(args).into_iter().any(|part| {
        part == "required"
            || part
                .split_once('(')
                .and_then(|(head, rest)| {
                    let valid_scope = !head.is_empty()
                        && !head.contains('=')
                        && head
                            .trim()
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
                    valid_scope.then(|| rest.strip_suffix(')')).flatten()
                })
                .is_some_and(has_bok_required_arg)
    })
}

pub(super) fn is_struct_bok_required_for_option(attr: &str, field_ty_compact: &str) -> bool {
    let inner_ty = field_ty_compact
        .strip_prefix("Option<")
        .and_then(|rest| rest.strip_suffix('>'));
    bok_attr_inner(attr)
        .is_some_and(|inner| has_struct_bok_required_for_option(inner, field_ty_compact, inner_ty))
}

fn has_struct_bok_required_for_option(
    args: &str,
    field_ty_compact: &str,
    inner_ty: Option<&str>,
) -> bool {
    split_top_level_args(args).into_iter().any(|part| {
        let Some((head, rest)) = part
            .split_once('(')
            .and_then(|(h, r)| r.strip_suffix(')').map(|body| (h.trim(), body)))
        else {
            return false;
        };
        match head {
            "on" => split_first_type_arg(rest).is_some_and(|(first, tail)| {
                has_bok_required_arg(tail) && {
                    let pat: String = first.chars().filter(|ch| !ch.is_whitespace()).collect();
                    type_pattern_matches(&pat, field_ty_compact)
                        || inner_ty.is_some_and(|inner| type_pattern_matches(&pat, inner))
                }
            }),
            scope
                if !scope.is_empty()
                    && !scope.contains('=')
                    && scope
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') =>
            {
                has_struct_bok_required_for_option(rest, field_ty_compact, inner_ty)
            }
            _ => false,
        }
    })
}

fn top_level_type_commas(input: &str) -> Vec<usize> {
    let bytes = input.as_bytes();
    let (mut paren, mut bracket, mut brace, mut angle) = (0usize, 0usize, 0usize, 0usize);
    let mut commas = Vec::new();
    for (idx, &byte) in bytes.iter().enumerate() {
        match byte {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'<' => angle += 1,
            b'>' if idx == 0 || bytes.get(idx - 1) != Some(&b'-') => {
                angle = angle.saturating_sub(1);
            }
            b',' if (paren | bracket | brace | angle) == 0 => commas.push(idx),
            _ => {}
        }
    }
    commas
}

fn split_first_type_arg(input: &str) -> Option<(&str, &str)> {
    let idx = *top_level_type_commas(input).first()?;
    Some((input.get(..idx)?.trim(), input.get(idx + 1..)?.trim()))
}

fn split_type_args(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for idx in top_level_type_commas(input) {
        if let Some(piece) = input.get(start..idx) {
            out.push(piece.trim());
        }
        start = idx + 1;
    }
    if let Some(tail) = input.get(start..).map(str::trim)
        && !tail.is_empty()
    {
        out.push(tail);
    }
    out
}

fn type_pattern_matches(pat: &str, actual: &str) -> bool {
    let norm_pat = normalize_option_type_path(pat);
    let norm_actual = normalize_option_type_path(actual);
    if norm_pat == "_" || norm_pat == norm_actual {
        return true;
    }
    match (
        split_generic_head_args(norm_pat),
        split_generic_head_args(norm_actual),
    ) {
        (Some((pat_head, pat_args)), Some((actual_head, actual_args)))
            if normalize_option_type_path(pat_head) == normalize_option_type_path(actual_head)
                && pat_args.len() == actual_args.len() =>
        {
            pat_args
                .iter()
                .zip(actual_args)
                .all(|(p, a)| type_pattern_matches(p, a))
        }
        _ => false,
    }
}

fn split_generic_head_args(ty: &str) -> Option<(&str, Vec<&str>)> {
    let open = ty.find('<')?;
    Some((
        ty.get(..open)?,
        split_type_args(ty.get(open + 1..)?.strip_suffix('>')?),
    ))
}

pub(super) fn option_field_signature(field_decl: Node<'_>, source: &[u8]) -> Option<String> {
    let ty = field_decl
        .child_by_field_name("type")
        .filter(|ty| ty.kind() == "generic_type")?;
    let base = ty
        .child_by_field_name("type")
        .and_then(|node| compact_text(node, source))?;
    let trimmed_base = base.strip_prefix("::").unwrap_or(&base);
    if !matches!(
        trimmed_base,
        "Option" | "core::option::Option" | "std::option::Option"
    ) {
        return None;
    }
    let full = compact_text(ty, source)?;
    Some(normalize_option_type_path(&full).to_owned())
}

fn normalize_option_type_path(raw: &str) -> &str {
    let trimmed = raw.strip_prefix("::").unwrap_or(raw);
    trimmed
        .strip_prefix("std::option::")
        .or_else(|| trimmed.strip_prefix("core::option::"))
        .unwrap_or(trimmed)
}

pub(super) fn has_word(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut rest = haystack;
    while let Some((before, after)) = rest.split_once(needle) {
        let left_ok = before.as_bytes().last().is_none_or(|b| !is_ident_byte(*b));
        let right_ok = after.as_bytes().first().is_none_or(|b| !is_ident_byte(*b));
        if left_ok && right_ok {
            return true;
        }
        rest = after;
    }
    false
}

const fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

pub(super) fn enclosing_impl(fn_node: Node<'_>) -> Option<Node<'_>> {
    fn_node
        .parent()
        .filter(|parent| parent.kind() == "declaration_list")
        .and_then(|decl_list| decl_list.parent())
        .filter(|parent| parent.kind() == "impl_item")
}

pub(super) fn impl_context(fn_node: Node<'_>, source: &[u8]) -> ImplContext {
    let Some(imp) = enclosing_impl(fn_node) else {
        return ImplContext::Free;
    };
    imp.child_by_field_name("trait")
        .map_or(ImplContext::Inherent, |tr| {
            match tr.utf8_text(source).ok().map(str::trim) {
                Some(name) if name == "FromStr" || name.ends_with("::FromStr") => {
                    ImplContext::FromStrTrait
                }
                Some(_) | None => ImplContext::OtherTrait,
            }
        })
}

pub(super) fn impl_target_derives_enum_str(fn_node: Node<'_>, source: &[u8]) -> bool {
    enclosing_impl(fn_node)
        .and_then(|imp| {
            let target = imp
                .child_by_field_name("type")
                .and_then(|ty| impl_type_name(ty, source))?;
            Some((imp.parent()?, target))
        })
        .is_some_and(|(scope, target_name)| {
            let mut cursor = scope.walk();
            scope
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "enum_item")
                .any(|enum_node| {
                    enum_node
                        .child_by_field_name("name")
                        .and_then(|name| name.utf8_text(source).ok())
                        .map(str::trim)
                        == Some(target_name)
                        && preceding_attr_texts(enum_node, source)
                            .iter()
                            .any(|attr| attr_derives_ident(attr, "EnumStr"))
                })
        })
}

fn impl_type_name<'a>(ty: Node<'a>, source: &'a [u8]) -> Option<&'a str> {
    match ty.kind() {
        "type_identifier" => ty.utf8_text(source).ok().map(str::trim),
        "generic_type" => ty
            .child_by_field_name("type")
            .and_then(|inner| impl_type_name(inner, source)),
        "scoped_type_identifier" => ty
            .child_by_field_name("name")
            .and_then(|name| name.utf8_text(source).ok())
            .map(str::trim),
        _ => None,
    }
}

pub(super) fn single_body_expr(block: Node<'_>) -> Option<Node<'_>> {
    unwrap_stmt_and_return(single_code_child(block)?)
}

pub(super) fn block_tail_expr(block: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = block.walk();
    let last = block
        .named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .last()?;
    unwrap_stmt_and_return(last)
}

fn unwrap_stmt_and_return(mut expr: Node<'_>) -> Option<Node<'_>> {
    if expr.kind() == "expression_statement" {
        expr = single_code_child(expr)?;
    }
    if expr.kind() == "return_expression" {
        expr = single_code_child(expr)?;
    }
    Some(expr)
}

fn param_nodes(params: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = params.walk();
    params
        .named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .collect()
}

fn ident_param<'a>(param: Node<'a>, source: &'a [u8]) -> Option<(&'a str, String)> {
    let name = (param.kind() == "parameter")
        .then(|| param.child_by_field_name("pattern"))
        .flatten()
        .filter(|pat| pat.kind() == "identifier")
        .and_then(|pat| pat.utf8_text(source).ok())
        .map(str::trim)?;
    let ty = param
        .child_by_field_name("type")
        .and_then(|ty_node| compact_text(ty_node, source))?;
    Some((name, ty))
}

pub(super) fn classify_params<'a>(params: Node<'a>, source: &'a [u8]) -> ParamShape<'a> {
    let nodes = param_nodes(params);
    match nodes.as_slice() {
        [only] => match only.kind() {
            "self_parameter" => match compact_text(*only, source).as_deref() {
                Some("self" | "&self") => ParamShape::ReceiverOnly,
                Some("mutself") => ParamShape::MutReceiverOnly,
                Some(_) | None => ParamShape::Other,
            },
            "parameter" => match ident_param(*only, source) {
                Some((name, ty)) => ParamShape::SingleArg { name, ty },
                None => ParamShape::Other,
            },
            _ => ParamShape::Other,
        },
        [first, second] if is_mut_self_param(*first, source) => {
            match ident_param(*second, source) {
                Some((name, _)) => ParamShape::MutReceiverAndArg { name },
                None => ParamShape::Other,
            }
        }
        _ => ParamShape::Other,
    }
}

fn is_mut_self_param(param: Node<'_>, source: &[u8]) -> bool {
    param.kind() == "self_parameter" && compact_text(param, source).as_deref() == Some("mutself")
}

pub(super) fn is_self_unit_variant(raw: &str) -> bool {
    raw.strip_prefix("Self::").is_some_and(|variant| {
        let mut chars = variant.chars();
        chars.next().is_some_and(|ch| ch.is_ascii_uppercase())
            && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

pub(super) fn is_wrapped_self_unit_variant(compact: &str) -> bool {
    compact
        .strip_prefix("Some(")
        .or_else(|| compact.strip_prefix("Ok("))
        .and_then(|inner| inner.strip_suffix(')'))
        .is_some_and(is_self_unit_variant)
}

pub(super) fn is_const_ident(ident: &str) -> bool {
    ident.len() >= 2
        && ident
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_uppercase())
        && ident
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

pub(super) fn is_runtime_static_ident(arg: Node<'_>, ident: &str, source: &[u8]) -> bool {
    let mut cur = arg.parent();
    while let Some(scope) = cur {
        let is_mod_scope = scope.kind() == "declaration_list"
            && scope
                .parent()
                .is_some_and(|parent| parent.kind() == "mod_item");
        if is_mod_scope || matches!(scope.kind(), "source_file" | "block") {
            let mut cursor = scope.walk();
            for item in scope.named_children(&mut cursor) {
                let declares_ident = matches!(item.kind(), "static_item" | "const_item")
                    && item
                        .child_by_field_name("name")
                        .and_then(|name| name.utf8_text(source).ok())
                        .map(str::trim)
                        == Some(ident);
                if declares_ident {
                    return item.kind() == "static_item"
                        && static_item_is_runtime_wrapper(item, source);
                }
            }
            if is_mod_scope && !module_imports_parent_ident(scope, ident, source) {
                return false;
            }
        }
        cur = scope.parent();
    }
    false
}

fn module_imports_parent_ident(scope: Node<'_>, ident: &str, source: &[u8]) -> bool {
    let mut cursor = scope.walk();
    scope
        .named_children(&mut cursor)
        .filter(|item| item.kind() == "use_declaration")
        .filter_map(|item| item.child_by_field_name("argument"))
        .filter_map(|arg| arg.utf8_text(source).ok())
        .map(str::trim)
        .any(|path| path.starts_with("super::") && (path.contains('*') || has_word(path, ident)))
}

fn static_item_is_runtime_wrapper(item: Node<'_>, source: &[u8]) -> bool {
    item.child_by_field_name("type")
        .and_then(|ty| ty.utf8_text(source).ok())
        .is_some_and(|ty| {
            [
                "Lazy", "LazyLock", "OnceLock", "OnceCell", "Mutex", "RwLock",
            ]
            .iter()
            .any(|wrapper| has_word(ty, wrapper))
        })
}

pub(super) fn subtree_has_syntax_tag(root: Node<'_>, tag: &str) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.kind() == tag {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

pub(super) fn subtree_has_include_str(root: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "macro_invocation"
            && cur
                .child_by_field_name("macro")
                .and_then(|mac| mac.utf8_text(source).ok())
                .is_some_and(|name| name.trim() == "include_str")
        {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}
