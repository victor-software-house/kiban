//! Native `rust/no-stringly-error-format` and `rust/no-passthrough-wrapper`
//! hygiene rules.

use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use kiban_syntax::Node;

use super::{emit_diag, first_code_child, is_inside_ancestor, single_code_child};

pub(super) const NO_STRINGLY_ERROR_FORMAT_RULE: &str = "rust/no-stringly-error-format";
pub(super) const NO_PASSTHROUGH_WRAPPER_RULE: &str = "rust/no-passthrough-wrapper";

pub(super) fn check_no_stringly_error_format(
    severity: Severity,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_error_variant = node
        .child_by_field_name("function")
        .filter(|func| func.kind() == "scoped_identifier")
        .and_then(|func| {
            let ty_path = func
                .child_by_field_name("path")
                .and_then(|p| p.utf8_text(source).ok())?;
            let variant = func
                .child_by_field_name("name")
                .filter(|n| n.kind() == "identifier")
                .and_then(|n| n.utf8_text(source).ok())?;
            Some((ty_path.trim(), variant.trim()))
        })
        .is_some_and(|(ty_path, variant)| {
            is_error_type_path(ty_path)
                && variant
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_uppercase())
        });

    let has_format_arg = is_error_variant
        && node
            .child_by_field_name("arguments")
            .filter(|args| args.kind() == "arguments")
            .is_some_and(|args| {
                let mut cursor = args.walk();
                args.named_children(&mut cursor).any(|arg| {
                    arg.kind() == "macro_invocation"
                        && arg
                            .child_by_field_name("macro")
                            .and_then(|mac| mac.utf8_text(source).ok())
                            .is_some_and(|name| {
                                matches!(name.trim(), "format" | "std::format" | "alloc::format")
                            })
                })
            });

    if has_format_arg {
        emit_diag(
            path,
            node,
            NO_STRINGLY_ERROR_FORMAT_RULE,
            severity,
            "Error tuple variant built with format!(...); declare a structured thiserror variant with named fields instead",
            r#"Declare a dedicated thiserror variant with named fields and keep formatting inside #[error("...")]."#,
            out,
        );
    }
}

fn is_error_type_path(ty_path: &str) -> bool {
    let last = ty_path.rsplit("::").next().unwrap_or("");
    let Some(prefix) = last.strip_suffix("Error") else {
        return false;
    };
    prefix.is_empty()
        || (prefix
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase())
            && prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

pub(super) fn check_no_passthrough_wrapper(
    severity: Severity,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some((fn_name, params, body)) = passthrough_candidate(node, source) else {
        return;
    };
    if is_forwarding_body(body, fn_name, &params, source) {
        emit_diag(
            path,
            node,
            NO_PASSTHROUGH_WRAPPER_RULE,
            severity,
            format!(
                "Re-export `{fn_name}` with `pub use` instead of writing a pass-through wrapper function"
            ),
            "Replace a pass-through wrapper with `pub use` (or `#[doc(inline)] pub use`) to avoid duplicating signatures and docs.",
            out,
        );
    }
}

fn passthrough_candidate<'a>(
    node: Node<'a>,
    source: &'a [u8],
) -> Option<(&'a str, Vec<&'a str>, Node<'a>)> {
    let eligible = has_direct_child(node, "visibility_modifier")
        && !has_direct_child(node, "type_parameters")
        && !has_extern_modifier(node)
        && !has_exempt_wrapper_attr(node, source)
        && !is_inside_ancestor(node, |ancestor| {
            matches!(ancestor.kind(), "impl_item" | "trait_item")
        });
    let fn_name = eligible
        .then(|| node.child_by_field_name("name"))
        .flatten()
        .filter(|name| name.kind() == "identifier")
        .and_then(|name| name.utf8_text(source).ok())
        .map(str::trim)?;
    let params = extract_simple_param_names(node.child_by_field_name("parameters")?, source)?;
    let body = node
        .child_by_field_name("body")
        .filter(|b| b.kind() == "block")?;
    Some((fn_name, params, body))
}

fn extract_simple_param_names<'a>(params_node: Node<'_>, source: &'a [u8]) -> Option<Vec<&'a str>> {
    let mut cursor = params_node.walk();
    params_node
        .named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .map(|child| {
            (child.kind() == "parameter")
                .then(|| child.child_by_field_name("pattern"))
                .flatten()
                .filter(|pat| pat.kind() == "identifier")
                .and_then(|pat| pat.utf8_text(source).ok())
                .map(str::trim)
        })
        .collect()
}

fn is_forwarding_body(body: Node<'_>, fn_name: &str, params: &[&str], source: &[u8]) -> bool {
    unwrap_forwarding_call(body)
        .filter(|call| {
            call.kind() == "call_expression"
                && call
                    .child_by_field_name("function")
                    .filter(|func| {
                        func.kind() == "scoped_identifier"
                            && func
                                .child_by_field_name("path")
                                .is_some_and(|path| is_reexportable_module_path(path, source))
                    })
                    .and_then(|func| func.child_by_field_name("name"))
                    .and_then(|name| name.utf8_text(source).ok())
                    .is_some_and(|name| name.trim() == fn_name)
        })
        .and_then(|call| call.child_by_field_name("arguments"))
        .filter(|args| args.kind() == "arguments")
        .and_then(|args| collect_ident_args(args, source))
        .is_some_and(|actual| actual.as_slice() == params)
}

const PRIMITIVE_TYPES: &[&str] = &[
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str",
];

fn is_reexportable_module_path(path: Node<'_>, source: &[u8]) -> bool {
    !matches!(
        path.kind(),
        "generic_type" | "bracketed_type" | "primitive_type"
    ) && path
        .utf8_text(source)
        .ok()
        .map(str::trim)
        .and_then(|raw| raw.rsplit("::").next().map(|seg| (raw, seg)))
        .is_some_and(|(raw, seg)| {
            let is_primitive_target = PRIMITIVE_TYPES.contains(&seg)
                && (!raw.contains("::")
                    || raw.contains("::primitive::")
                    || raw.starts_with("primitive::"));
            !seg.is_empty()
                && !seg.starts_with(|ch: char| ch.is_ascii_uppercase())
                && !is_primitive_target
        })
}

fn unwrap_forwarding_call(body: Node<'_>) -> Option<Node<'_>> {
    let stmt = single_code_child(body)?;
    let expr = match stmt.kind() {
        "return_expression" => first_code_child(stmt),
        "expression_statement" => first_code_child(stmt)
            .filter(|inner| inner.kind() == "return_expression")
            .and_then(first_code_child),
        _ => Some(stmt),
    }?;
    if expr.kind() == "await_expression" {
        first_code_child(expr)
    } else {
        Some(expr)
    }
}

fn collect_ident_args<'a>(args: Node<'_>, source: &'a [u8]) -> Option<Vec<&'a str>> {
    let mut cursor = args.walk();
    args.named_children(&mut cursor)
        .filter(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
        .map(|arg| {
            (arg.kind() == "identifier")
                .then(|| arg.utf8_text(source).ok().map(str::trim))
                .flatten()
        })
        .collect()
}

fn has_direct_child(node: Node<'_>, syntax_name: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| child.kind() == syntax_name)
}

fn has_extern_modifier(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == "function_modifiers")
        .is_some_and(|mods| has_direct_child(mods, "extern_modifier"))
}

fn has_exempt_wrapper_attr(node: Node<'_>, source: &[u8]) -> bool {
    let mut sib = node.prev_sibling();
    while let Some(prev) = sib {
        match prev.kind() {
            "attribute_item" => {
                if prev.utf8_text(source).is_ok_and(|text| {
                    text.contains("no_mangle")
                        || text.contains("export_name")
                        || text.contains("cfg(")
                }) {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sib = prev.prev_sibling();
    }
    false
}
