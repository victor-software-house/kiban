//! Pure Tree-sitter checks for native `@std/rust` `bok` rules.
//!
//! Each check returns `Option<BokFinding>`. [`crate::rules::RuleContext`]
//! turns that finding into a diagnostic once.

mod ast;

use kiban_syntax::Node;

use self::ast::{
    ImplContext, ParamShape, attr_derives_ident, attr_has_serde_key, block_tail_expr,
    classify_params, has_word, impl_context, impl_target_derives_enum_str, is_const_ident,
    is_plain_bok_default_attr, is_runtime_static_ident, is_self_unit_variant,
    is_wrapped_self_unit_variant, preceding_attr_texts, single_body_expr, subtree_has_include_str,
    subtree_has_syntax_tag,
};
use super::{
    BokPassthroughDefaults, DuplicateSerdeBokDefaults, ManualEnumStrMatchDefaults,
    ManualWithSetterLadderDefaults, RepeatedBokDefaultDefaults, StaticTomlLazyLockDefaults,
    finding::BokFinding,
};
use crate::rules::rust::hygiene::{compact_text, single_code_child};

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
    let has_guard = pat.child_by_field_name("condition").is_some();
    let is_unguarded_literal = !has_guard && subtree_has_syntax_tag(pat, "string_literal");
    let (is_pure_expr, expr_node) = match arm.child_by_field_name("value") {
        Some(node) if node.kind() == "block" => single_body_expr(node).map_or_else(
            || (false, block_tail_expr(node)),
            |single| (true, Some(single)),
        ),
        other => (true, other),
    };
    let val = expr_node.and_then(|node| compact_text(node, source));
    match (is_unguarded_literal && is_pure_expr, val.as_deref()) {
        (true, Some(text)) if is_wrapped_self_unit_variant(text) => StrToUnitArm::LiteralVariant,
        (true | false, Some(text)) if text.starts_with("Some(") || text.starts_with("Ok(") => {
            StrToUnitArm::NonLiteralSuccess
        }
        (true | false, Some(_) | None) => StrToUnitArm::Ignored,
    }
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
