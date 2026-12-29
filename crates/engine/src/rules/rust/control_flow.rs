use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use kiban_syntax::{Node, node_span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChainForm {
    Compare,
    IfLet,
}

pub(super) fn check_if_else_enum_chain(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_nested = node
        .parent()
        .is_some_and(|parent| parent.kind() == "else_clause");
    let Some(((head_kind, head_target), (next_kind, next_target))) = (!is_nested)
        .then(|| extract_enum_condition(node, source))
        .flatten()
        .zip(
            node.child_by_field_name("alternative")
                .and_then(first_named_child)
                .filter(|next_if| next_if.kind() == "if_expression")
                .and_then(|next_if| extract_enum_condition(next_if, source)),
        )
    else {
        return;
    };
    if head_kind == next_kind && head_target == next_target {
        out.push(Diagnostic {
            rule_id: "rust/if-else-enum-chain".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "replace if/else-if chain over enum variants with a match expression"
                .to_owned(),
            note: Some(
                "Rewrite enum variant if/else chains as `match` for exhaustiveness and jump-table lowering."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

pub(super) fn check_match_arm_if_else(path: &str, node: Node<'_>, out: &mut Vec<Diagnostic>) {
    let unguarded_single_pat = node.child_by_field_name("pattern").is_some_and(|pattern| {
        pattern.child_by_field_name("condition").is_none()
            && !has_descendant_node(pattern, "or_pattern")
    });
    let Some((value, consequence, alt_block)) = unguarded_single_pat
        .then(|| node.child_by_field_name("value"))
        .flatten()
        .filter(|value| value.kind() == "block")
        .and_then(|value| {
            let if_expr = single_code_child(value).map(unwrap_expr_stmt)?;
            (if_expr.kind() == "if_expression")
                .then(|| if_expr.child_by_field_name("condition"))
                .flatten()
                .filter(|cond| {
                    cond.kind() != "let_condition" && !has_descendant_node(*cond, "let_condition")
                })?;
            let consequence = if_expr.child_by_field_name("consequence")?;
            let alt_block = if_expr
                .child_by_field_name("alternative")
                .and_then(first_named_child)
                .filter(|alt| alt.kind() == "block")?;
            Some((value, consequence, alt_block))
        })
    else {
        return;
    };
    if single_code_child(consequence).is_some()
        && single_code_child(alt_block).is_some()
        && !has_descendant_node(value, "attribute_item")
    {
        out.push(Diagnostic {
            rule_id: "rust/match-arm-if-else".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "flatten braced if/else inside an unguarded match arm into a match guard"
                .to_owned(),
            note: Some(
                "Write `Pat if cond => a, Pat => b` or drop the outer braces for a single-line if/else."
                    .to_owned(),
            ),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

fn extract_enum_condition<'a>(if_node: Node<'_>, source: &'a [u8]) -> Option<(ChainForm, &'a str)> {
    let cond = if_node.child_by_field_name("condition")?;
    match cond.kind() {
        "let_condition" => {
            let pat = cond.child_by_field_name("pattern")?;
            let val = cond.child_by_field_name("value")?;
            if !pattern_is_enum_variant(pat, source) {
                return None;
            }
            Some((ChainForm::IfLet, val.utf8_text(source).ok()?.trim()))
        }
        "binary_expression" => {
            let left = cond.child_by_field_name("left")?;
            let op = cond.child_by_field_name("operator")?;
            let right = cond.child_by_field_name("right")?;
            if op.utf8_text(source).ok()? != "==" || !is_scoped_enum_variant(right, source) {
                return None;
            }
            Some((ChainForm::Compare, left.utf8_text(source).ok()?.trim()))
        }
        "macro_invocation" => extract_matches_macro(cond, source),
        _ => None,
    }
}

fn extract_matches_macro<'a>(node: Node<'_>, source: &'a [u8]) -> Option<(ChainForm, &'a str)> {
    let mac = node.child_by_field_name("macro")?;
    let name = mac.utf8_text(source).ok()?.trim();
    if name.rsplit("::").next() != Some("matches") {
        return None;
    }
    let mut cursor = node.walk();
    let token_tree = node
        .children(&mut cursor)
        .find(|child| child.kind() == "token_tree")?;
    let raw = token_tree.utf8_text(source).ok()?.trim();
    let inner = raw
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
        .or_else(|| raw.strip_prefix('{').and_then(|s| s.strip_suffix('}')))?;
    let (target, pat_part) = split_first_top_level_comma(inner)?;
    let first_arm = pat_part.split('|').next()?.trim();
    text_starts_with_enum_variant(first_arm).then(|| (ChainForm::Compare, target.trim()))
}

fn pattern_is_enum_variant(pattern: Node<'_>, source: &[u8]) -> bool {
    match pattern.kind() {
        "scoped_identifier" => is_scoped_enum_variant(pattern, source),
        "tuple_struct_pattern" | "struct_pattern" => pattern
            .child_by_field_name("type")
            .is_some_and(|ty| is_scoped_enum_variant(ty, source)),
        _ => false,
    }
}

fn is_scoped_enum_variant(node: Node<'_>, source: &[u8]) -> bool {
    (node.kind() == "scoped_identifier")
        .then(|| {
            node.child_by_field_name("path")
                .and_then(|p| p.utf8_text(source).ok())
                .zip(
                    node.child_by_field_name("name")
                        .and_then(|n| n.utf8_text(source).ok()),
                )
        })
        .flatten()
        .is_some_and(|(path_text, variant_text)| {
            let enum_seg = path_text.trim().rsplit("::").next().unwrap_or("");
            starts_uppercase(enum_seg) && is_variant_name(variant_text.trim())
        })
}

fn text_starts_with_enum_variant(text: &str) -> bool {
    let head = text
        .split(|ch: char| ch.is_whitespace() || matches!(ch, '(' | '{' | ','))
        .next()
        .unwrap_or("");
    let Some((prefix, variant)) = head.rsplit_once("::") else {
        return false;
    };
    let enum_seg = prefix.rsplit("::").next().unwrap_or("");
    starts_uppercase(enum_seg) && is_variant_name(variant)
}

fn starts_uppercase(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_uppercase())
}

fn is_variant_name(name: &str) -> bool {
    if !starts_uppercase(name) {
        return false;
    }
    let all_caps = name.len() >= 2
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
    !all_caps
}

fn split_first_top_level_comma(input: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    for (idx, byte) in input.bytes().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                let (left, right_with_comma) = input.split_at_checked(idx)?;
                return Some((left, right_with_comma.strip_prefix(',')?));
            }
            _ => {}
        }
    }
    None
}

fn first_named_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
}

fn single_code_child(block: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = block.walk();
    let mut found = None;
    for child in block.named_children(&mut cursor) {
        if matches!(child.kind(), "line_comment" | "block_comment") {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(child);
    }
    found
}

fn unwrap_expr_stmt(node: Node<'_>) -> Node<'_> {
    if node.kind() == "expression_statement" {
        first_named_child(node).unwrap_or(node)
    } else {
        node
    }
}

fn has_descendant_node(root: Node<'_>, syntax_name: &str) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.kind() == syntax_name {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}
