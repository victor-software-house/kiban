//! Pure Tree-sitter checks for `bok` default and embedded config rules.

use kiban_syntax::Node;

use super::{
    ast::{
        has_word, is_bok_required_attr, is_const_ident, is_plain_bok_default_attr,
        is_runtime_static_ident, preceding_attr_texts, subtree_has_include_str,
    },
    type_pattern::{is_struct_bok_required_for_option, option_field_signature},
};
use crate::rules::rust::{
    bok::{RepeatedBokDefaultDefaults, StaticTomlLazyLockDefaults, finding::BokFinding},
    hygiene::compact_text,
};

pub(in crate::rules::rust::bok) fn check_no_repeated_bok_default(
    cfg: RepeatedBokDefaultDefaults,
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'static>> {
    let body = node
        .child_by_field_name("body")
        .filter(|body| body.kind() == "field_declaration_list")?;
    let mut cursor = body.walk();
    let count = body
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "attribute_item")
        .filter_map(|child| child.utf8_text(source).ok())
        .filter(|attr_text| is_plain_bok_default_attr(attr_text))
        .count();

    (count >= cfg.min_fields).then_some(BokFinding::RepeatedBokDefault {
        count,
        limit: cfg.min_fields,
    })
}

pub(in crate::rules::rust::bok) fn check_no_redundant_bok_default_option(
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'static>> {
    let field_ty_compact = option_field_signature(node, source)?;
    let attrs = preceding_attr_texts(node, source);
    let has_plain_default = attrs.iter().any(|attr| is_plain_bok_default_attr(attr));
    let struct_has_required = node
        .parent()
        .and_then(|body| body.parent())
        .filter(|item| item.kind() == "struct_item")
        .is_some_and(|item| {
            preceding_attr_texts(item, source)
                .iter()
                .any(|attr| is_struct_bok_required_for_option(attr, &field_ty_compact))
        });
    let has_required = struct_has_required || attrs.iter().any(|attr| is_bok_required_attr(attr));
    (has_plain_default && !has_required).then_some(BokFinding::RedundantBokDefaultOption)
}

pub(in crate::rules::rust::bok) fn check_no_static_toml_lazylock(
    cfg: &StaticTomlLazyLockDefaults,
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'static>> {
    let expr = node
        .child_by_field_name("type")
        .and_then(|ty| ty.utf8_text(source).ok())
        .filter(|ty_text| has_word(ty_text, "LazyLock"))
        .and_then(|_| node.child_by_field_name("value"))?;

    contains_embedded_config_parse(expr, &cfg.embed_parse_fns, source)
        .then_some(BokFinding::StaticTomlLazyLock)
}

fn contains_embedded_config_parse(
    root: Node<'_>,
    embed_parse_fns: &[String],
    source: &[u8],
) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "call_expression" && is_embedded_parse_call(cur, embed_parse_fns, source) {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn is_embedded_parse_call(call: Node<'_>, embed_parse_fns: &[String], source: &[u8]) -> bool {
    let fn_ok = call
        .child_by_field_name("function")
        .and_then(|func| compact_text(func, source))
        .is_some_and(|name| {
            let base = name
                .split_once("::<")
                .map_or(name.as_str(), |(head, _)| head);
            embed_parse_fns.iter().any(|entry| entry == base)
        });
    let Some(args) = fn_ok
        .then(|| call.child_by_field_name("arguments"))
        .flatten()
    else {
        return false;
    };
    let mut cursor = args.walk();
    args.named_children(&mut cursor)
        .any(|arg| is_embedded_text_arg(arg, source))
}

fn is_embedded_text_arg(arg: Node<'_>, source: &[u8]) -> bool {
    match arg.kind() {
        "string_literal" | "raw_string_literal" => true,
        "identifier" => arg
            .utf8_text(source)
            .ok()
            .map(str::trim)
            .is_some_and(|ident| {
                is_const_ident(ident) && !is_runtime_static_ident(arg, ident, source)
            }),
        "scoped_identifier" => arg
            .child_by_field_name("name")
            .and_then(|name| name.utf8_text(source).ok())
            .map(str::trim)
            .is_some_and(is_const_ident),
        "reference_expression" => arg
            .child_by_field_name("value")
            .is_some_and(|value| is_embedded_text_arg(value, source)),
        _ => subtree_has_include_str(arg, source),
    }
}
