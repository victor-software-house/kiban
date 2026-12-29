//! Pure Tree-sitter checks for native `@std/rust` `bok` rules.
//!
//! Each check returns `Option<BokFinding>`. [`crate::rules::RuleContext`]
//! turns that finding into a diagnostic once.

use kiban_syntax::Node;

use super::{
    BokPassthroughDefaults, DuplicateSerdeBokDefaults, ManualEnumStrMatchDefaults,
    ManualWithSetterLadderDefaults, RepeatedBokDefaultDefaults, StaticTomlLazyLockDefaults,
    finding::BokFinding,
};
use crate::rules::rust::hygiene::{compact_text, single_code_child};

/// Kind of `impl` block around a `function_item`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImplContext {
    Free,
    Inherent,
    FromStrTrait,
    OtherTrait,
}

/// Parameter shape used by `bok` method rules.
#[derive(Debug, PartialEq, Eq)]
enum ParamShape<'a> {
    ReceiverOnly,
    MutReceiverOnly,
    SingleArg { name: &'a str, ty: String },
    MutReceiverAndArg { name: &'a str },
    Other,
}

/// Direction of a manual enum/string match method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManualMatchDirection {
    UnitToStr,
    StrToUnit,
}

/// Kind of `match_arm` inside a string-to-enum parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StrToUnitArm {
    LiteralVariant,
    NonLiteralSuccess,
    Ignored,
}

/// State of a `#[derive(...)]` / `#[serde(...)]` enum target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnumSerdeStatus {
    Skip,
    Duplicated,
    Clean,
}

pub(super) fn check_no_duplicate_serde_bok(
    cfg: &DuplicateSerdeBokDefaults,
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'static>> {
    match classify_enum_serde(cfg, node, source) {
        EnumSerdeStatus::Skip | EnumSerdeStatus::Clean => None,
        EnumSerdeStatus::Duplicated => Some(BokFinding::DuplicateSerdeBok),
    }
}

fn classify_enum_serde(
    cfg: &DuplicateSerdeBokDefaults,
    node: Node<'_>,
    source: &[u8],
) -> EnumSerdeStatus {
    let attrs = preceding_attr_texts(node, source);
    let has_enum_str = attrs.iter().any(|attr| attr_derives_ident(attr, "EnumStr"));
    let is_exempt = attrs.iter().any(|attr| {
        cfg.exempt_derives
            .iter()
            .any(|exempt| has_word(attr, exempt))
    });
    match (has_enum_str, is_exempt) {
        (false, _) | (_, true) => return EnumSerdeStatus::Skip,
        (true, false) => {}
    }

    let dup_on_enum = attrs.iter().any(|attr| {
        attr_derives_ident(attr, "Serialize")
            || attr_derives_ident(attr, "Deserialize")
            || attr_has_serde_key(attr, &cfg.enum_serde_keys)
    });
    let dup_on_variant = node
        .child_by_field_name("body")
        .filter(|body| body.kind() == "enum_variant_list")
        .is_some_and(|list| {
            let mut cursor = list.walk();
            list.named_children(&mut cursor)
                .filter(|child| child.kind() == "attribute_item")
                .filter_map(|child| child.utf8_text(source).ok())
                .any(|attr_text| attr_has_serde_key(attr_text, &cfg.variant_serde_keys))
        });

    match (dup_on_enum, dup_on_variant) {
        (false, false) => EnumSerdeStatus::Clean,
        (true, _) | (_, true) => EnumSerdeStatus::Duplicated,
    }
}

pub(super) fn check_no_bok_passthrough_method(
    cfg: &BokPassthroughDefaults,
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'static>> {
    let is_exempt = node
        .child_by_field_name("name")
        .and_then(|name| name.utf8_text(source).ok())
        .map(str::trim)
        .is_some_and(|name| cfg.exempt_methods.iter().any(|ex| ex == name));
    let (params, compact_expr) = (!is_exempt)
        .then(|| {
            node.child_by_field_name("parameters").zip(
                node.child_by_field_name("body")
                    .filter(|body| body.kind() == "block")
                    .and_then(single_body_expr)
                    .and_then(|expr| compact_text(expr, source)),
            )
        })
        .flatten()?;

    let forwards = match (impl_context(node, source), classify_params(params, source)) {
        (ImplContext::Inherent, ParamShape::ReceiverOnly)
            if impl_target_derives_enum_str(node, source) =>
        {
            cfg.forwarded_methods
                .iter()
                .any(|method| compact_expr == format!("self.{method}()"))
        }
        (ImplContext::Inherent, ParamShape::SingleArg { name, ty: _ })
            if impl_target_derives_enum_str(node, source) =>
        {
            cfg.forwarded_methods
                .iter()
                .any(|method| compact_expr == format!("Self::{method}({name})"))
        }
        (
            ImplContext::Free
            | ImplContext::Inherent
            | ImplContext::FromStrTrait
            | ImplContext::OtherTrait,
            ParamShape::ReceiverOnly
            | ParamShape::MutReceiverOnly
            | ParamShape::SingleArg { name: _, ty: _ }
            | ParamShape::MutReceiverAndArg { name: _ }
            | ParamShape::Other,
        ) => false,
    };

    forwards.then_some(BokFinding::BokPassthroughMethod)
}

pub(super) fn check_no_repeated_bok_default(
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

pub(super) fn check_no_manual_enum_str_match(
    cfg: &ManualEnumStrMatchDefaults,
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'static>> {
    let ((fn_name, params), match_node) = node
        .child_by_field_name("name")
        .and_then(|name| name.utf8_text(source).ok())
        .map(str::trim)
        .zip(node.child_by_field_name("parameters"))
        .zip(
            node.child_by_field_name("body")
                .filter(|body| body.kind() == "block")
                .and_then(single_body_expr)
                .filter(|expr| expr.kind() == "match_expression"),
        )?;

    let direction = classify_manual_match_direction(cfg, node, fn_name, params, source)?;
    let is_manual_table = match direction {
        ManualMatchDirection::UnitToStr => {
            is_manual_unit_to_str_match(match_node, cfg.min_variants, source)
        }
        ManualMatchDirection::StrToUnit => {
            is_manual_str_to_unit_match(match_node, cfg.min_variants, source)
        }
    };

    is_manual_table.then_some(BokFinding::ManualEnumStrMatch)
}

fn classify_manual_match_direction(
    cfg: &ManualEnumStrMatchDefaults,
    node: Node<'_>,
    fn_name: &str,
    params: Node<'_>,
    source: &[u8],
) -> Option<ManualMatchDirection> {
    match (impl_context(node, source), classify_params(params, source)) {
        (ImplContext::Inherent, ParamShape::ReceiverOnly)
            if cfg.as_str_methods.iter().any(|name| name == fn_name) =>
        {
            Some(ManualMatchDirection::UnitToStr)
        }
        (ImplContext::Inherent, ParamShape::SingleArg { name: _, ty })
            if ty == "&str" && cfg.parse_methods.iter().any(|name| name == fn_name) =>
        {
            Some(ManualMatchDirection::StrToUnit)
        }
        (ImplContext::FromStrTrait, ParamShape::SingleArg { name: _, ty })
            if ty == "&str" && fn_name == "from_str" =>
        {
            Some(ManualMatchDirection::StrToUnit)
        }
        (
            ImplContext::Free
            | ImplContext::Inherent
            | ImplContext::FromStrTrait
            | ImplContext::OtherTrait,
            ParamShape::ReceiverOnly
            | ParamShape::MutReceiverOnly
            | ParamShape::SingleArg { name: _, ty: _ }
            | ParamShape::MutReceiverAndArg { name: _ }
            | ParamShape::Other,
        ) => None,
    }
}

pub(super) fn check_no_manual_with_setter_ladder<'a>(
    cfg: &'a ManualWithSetterLadderDefaults,
    node: Node<'_>,
    source: &[u8],
) -> Option<BokFinding<'a>> {
    let body = (node.child_by_field_name("trait").is_none())
        .then(|| node.child_by_field_name("body"))
        .flatten()
        .filter(|body| body.kind() == "declaration_list")?;
    let mut cursor = body.walk();
    let count = body
        .named_children(&mut cursor)
        .filter(|child| {
            child.kind() == "function_item" && is_manual_with_setter(*child, &cfg.prefix, source)
        })
        .count();

    (count >= cfg.min_methods).then_some(BokFinding::ManualWithSetterLadder { count, config: cfg })
}

pub(super) fn check_no_static_toml_lazylock(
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

fn preceding_attr_texts<'a>(node: Node<'a>, source: &'a [u8]) -> Vec<&'a str> {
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

fn attr_derives_ident(attr: &str, ident: &str) -> bool {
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

fn attr_has_serde_key(attr: &str, keys: &[String]) -> bool {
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

fn is_plain_bok_default_attr(attr: &str) -> bool {
    attr.trim()
        .strip_prefix("#[bok(")
        .and_then(|inner| inner.strip_suffix(")]"))
        .is_some_and(|inner| inner.split(',').any(|part| part.trim() == "default"))
}

fn has_word(haystack: &str, needle: &str) -> bool {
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

fn enclosing_impl(fn_node: Node<'_>) -> Option<Node<'_>> {
    fn_node
        .parent()
        .filter(|parent| parent.kind() == "declaration_list")
        .and_then(|decl_list| decl_list.parent())
        .filter(|parent| parent.kind() == "impl_item")
}

fn impl_context(fn_node: Node<'_>, source: &[u8]) -> ImplContext {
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

fn impl_target_derives_enum_str(fn_node: Node<'_>, source: &[u8]) -> bool {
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

fn single_body_expr(block: Node<'_>) -> Option<Node<'_>> {
    let mut expr = single_code_child(block)?;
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

fn classify_params<'a>(params: Node<'a>, source: &'a [u8]) -> ParamShape<'a> {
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

fn is_manual_unit_to_str_match(match_node: Node<'_>, min_variants: usize, source: &[u8]) -> bool {
    let Some(block) = match_node
        .child_by_field_name("value")
        .and_then(|val| compact_text(val, source))
        .filter(|scrutinee| matches!(scrutinee.as_str(), "self" | "*self"))
        .and_then(|_| match_node.child_by_field_name("body"))
        .filter(|body| body.kind() == "match_block")
    else {
        return false;
    };
    let mut cursor = block.walk();
    let mut count = 0usize;
    for arm in block
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "match_arm")
    {
        if !is_unit_to_str_arm(arm, source) {
            return false;
        }
        count += 1;
    }
    count >= min_variants
}

fn is_unit_to_str_arm(arm: Node<'_>, source: &[u8]) -> bool {
    let pat_ok = arm
        .child_by_field_name("pattern")
        .and_then(|pat| pat.utf8_text(source).ok())
        .map(str::trim)
        .is_some_and(is_self_unit_variant);
    let val_ok = arm
        .child_by_field_name("value")
        .filter(|val| val.kind() == "string_literal")
        .and_then(|val| val.utf8_text(source).ok())
        .map(str::trim)
        .is_some_and(|lit| {
            lit.strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .is_some_and(|inner| !inner.is_empty() && !inner.chars().any(char::is_whitespace))
        });
    pat_ok && val_ok
}

fn is_manual_str_to_unit_match(match_node: Node<'_>, min_variants: usize, source: &[u8]) -> bool {
    let Some(block) = match_node
        .child_by_field_name("body")
        .filter(|body| body.kind() == "match_block")
    else {
        return false;
    };
    let mut cursor = block.walk();
    let mut matched_arms = 0usize;
    for arm in block
        .named_children(&mut cursor)
        .filter(|child| child.kind() == "match_arm")
    {
        match classify_str_to_unit_arm(arm, source) {
            StrToUnitArm::LiteralVariant => matched_arms += 1,
            StrToUnitArm::NonLiteralSuccess => return false,
            StrToUnitArm::Ignored => {}
        }
    }
    matched_arms >= min_variants
}

fn classify_str_to_unit_arm(arm: Node<'_>, source: &[u8]) -> StrToUnitArm {
    let Some(pat) = arm.child_by_field_name("pattern") else {
        return StrToUnitArm::Ignored;
    };
    let val = arm
        .child_by_field_name("value")
        .and_then(|node| compact_text(node, source));
    let has_guard = pat.child_by_field_name("condition").is_some();
    let is_unguarded_literal = !has_guard && subtree_has_syntax_tag(pat, "string_literal");
    match (is_unguarded_literal, val.as_deref()) {
        (true, Some(text)) if is_wrapped_self_unit_variant(text) => StrToUnitArm::LiteralVariant,
        (true | false, Some(text)) if text.starts_with("Some(") || text.starts_with("Ok(") => {
            StrToUnitArm::NonLiteralSuccess
        }
        (true | false, Some(_) | None) => StrToUnitArm::Ignored,
    }
}

fn is_self_unit_variant(raw: &str) -> bool {
    raw.strip_prefix("Self::").is_some_and(|variant| {
        let mut chars = variant.chars();
        chars.next().is_some_and(|ch| ch.is_ascii_uppercase())
            && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

fn is_wrapped_self_unit_variant(compact: &str) -> bool {
    compact
        .strip_prefix("Some(")
        .or_else(|| compact.strip_prefix("Ok("))
        .and_then(|inner| inner.strip_suffix(')'))
        .is_some_and(is_self_unit_variant)
}

fn is_manual_with_setter(fn_node: Node<'_>, prefix: &str, source: &[u8]) -> bool {
    let mut cursor = fn_node.walk();
    let signature_ok = fn_node
        .named_children(&mut cursor)
        .any(|child| child.kind() == "visibility_modifier")
        && fn_node
            .child_by_field_name("name")
            .and_then(|name| name.utf8_text(source).ok())
            .is_some_and(|name| name.trim().starts_with(prefix))
        && fn_node
            .child_by_field_name("return_type")
            .and_then(|ret| ret.utf8_text(source).ok())
            .is_some_and(|ret| ret.trim() == "Self");

    let Some((params, (assign_rhs, true))) = signature_ok
        .then(|| {
            fn_node.child_by_field_name("parameters").zip(
                fn_node
                    .child_by_field_name("body")
                    .filter(|body| body.kind() == "block")
                    .and_then(|body| two_stmt_field_assign(body, source)),
            )
        })
        .flatten()
    else {
        return false;
    };

    match (classify_params(params, source), assign_rhs.as_str()) {
        (ParamShape::MutReceiverOnly, "true" | "false") => true,
        (ParamShape::MutReceiverAndArg { name }, rhs) => is_forwarding_setter_rhs(rhs, name),
        (
            ParamShape::ReceiverOnly
            | ParamShape::MutReceiverOnly
            | ParamShape::SingleArg { name: _, ty: _ }
            | ParamShape::Other,
            _,
        ) => false,
    }
}

fn is_forwarding_setter_rhs(rhs: &str, arg: &str) -> bool {
    rhs == arg
        || rhs == format!("{arg}.into()")
        || rhs == format!("Some({arg})")
        || rhs == format!("Some({arg}.into())")
}

fn is_mut_self_param(param: Node<'_>, source: &[u8]) -> bool {
    param.kind() == "self_parameter" && compact_text(param, source).as_deref() == Some("mutself")
}

fn two_stmt_field_assign(block: Node<'_>, source: &[u8]) -> Option<(String, bool)> {
    let mut cursor = block.walk();
    let stmts: Vec<Node<'_>> = block
        .named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .collect();
    let [first, second] = stmts.as_slice() else {
        return None;
    };
    let assign = (first.kind() == "expression_statement")
        .then(|| single_code_child(*first))
        .flatten()
        .filter(|node| node.kind() == "assignment_expression")?;
    let lhs_is_self_field = assign
        .child_by_field_name("left")
        .filter(|left| left.kind() == "field_expression")
        .and_then(|left| left.child_by_field_name("value"))
        .is_some_and(|recv| recv.kind() == "self");
    let rhs = lhs_is_self_field
        .then(|| assign.child_by_field_name("right"))
        .flatten()
        .and_then(|right| compact_text(right, source))?;
    Some((rhs, second.kind() == "self"))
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
            .is_some_and(is_const_ident),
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

fn is_const_ident(ident: &str) -> bool {
    ident.len() >= 2
        && ident
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_uppercase())
        && ident
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn subtree_has_syntax_tag(root: Node<'_>, tag: &str) -> bool {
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

fn subtree_has_include_str(root: Node<'_>, source: &[u8]) -> bool {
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
