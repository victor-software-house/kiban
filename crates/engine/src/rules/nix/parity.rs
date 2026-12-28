//! Remaining 10 Nix parity rules for `@std/nix`.

use kiban_core::diagnostic::Diagnostic;
use kiban_syntax::Node;

use super::ends_with_word;
use crate::rules::push_error_diag;

const DERIVATION_BUILDERS: &[&str] = &[
    "mkDerivation",
    "linkFarm",
    "writeShellApplication",
    "writeShellScript",
    "writeShellScriptBin",
    "runCommand",
    "runCommandLocal",
    "runCommandCC",
    "runCommandNoCC",
    "writeText",
    "writeTextFile",
    "writeTextDir",
    "symlinkJoin",
    "buildEnv",
];

pub(super) fn check_no_bare_dot_src(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some(attrpath) = node.child_by_field_name("attrpath") else {
        return;
    };
    let Some(expr) = node.child_by_field_name("expression") else {
        return;
    };
    if attrpath.utf8_text(source).ok() == Some("src")
        && expr.kind() == "path_expression"
        && expr.utf8_text(source).ok() == Some("./.")
    {
        push_error_diag(
            path,
            node,
            "nix/no-bare-dot-src",
            "Avoid bare `src = ./.` which depends on the checkout folder name",
            r#"Use `lib.fileset.toSource` or `builtins.path { name = "..."; path = ./.; }`."#,
            out,
        );
    }
}

pub(super) fn check_no_impure_nixpkgs_import(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some((arg, inner_arg)) = node
        .child_by_field_name("function")
        .filter(|func| func.kind() == "apply_expression")
        .zip(
            node.child_by_field_name("argument")
                .filter(|arg| arg.kind() == "attrset_expression"),
        )
        .and_then(|(func, arg)| {
            let inner_fn = func.child_by_field_name("function")?;
            (inner_fn.kind() == "variable_expression"
                && inner_fn.utf8_text(source).ok() == Some("import"))
            .then(|| func.child_by_field_name("argument").map(|ia| (arg, ia)))
            .flatten()
        })
    else {
        return;
    };
    let targets_nixpkgs =
        inner_arg
            .utf8_text(source)
            .is_ok_and(|target_text| match inner_arg.kind() {
                "variable_expression" => target_text == "nixpkgs",
                "select_expression" => {
                    target_text == "nixpkgs" || target_text.ends_with(".nixpkgs")
                }
                "spath_expression" => target_text.starts_with("<nixpkgs"),
                _ => false,
            });
    if targets_nixpkgs
        && !(attrset_defines_key(arg, source, "config")
            && attrset_defines_key(arg, source, "overlays"))
    {
        push_error_diag(
            path,
            node,
            "nix/no-impure-nixpkgs-import",
            "Set `config` and `overlays` explicitly when importing Nixpkgs",
            "Prefer `nixpkgs.legacyPackages.${system}` or pass `config = { }; overlays = [ ];`.",
            out,
        );
    }
}

pub(super) fn check_no_inline_derivation_in_list(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if node.parent().is_none_or(|p| p.kind() != "list_expression") {
        return;
    }
    let Some(expr) = node.child_by_field_name("expression") else {
        return;
    };
    if is_derivation_builder_call(expr, source) {
        push_error_diag(
            path,
            node,
            "nix/no-inline-derivation-in-list",
            "Bind custom derivations in `let` instead of building them inside a list",
            "Define a named binding in `let` and reference its name in the list.",
            out,
        );
    }
}

pub(super) fn check_no_nested_shallow_update(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if node
        .child_by_field_name("operator")
        .and_then(|op| op.utf8_text(source).ok())
        == Some("//")
        && let Some(right) = node
            .child_by_field_name("right")
            .filter(|right| right.kind() == "attrset_expression")
        && attrset_has_nested_attrset_binding(right)
    {
        push_error_diag(
            path,
            node,
            "nix/no-nested-shallow-update",
            "Shallow `//` update replaces an entire nested attribute set",
            "Use `lib.recursiveUpdate` when updating nested attribute sets.",
            out,
        );
    }
}

pub(super) fn check_no_substitute_all(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    if func
        .utf8_text(source)
        .is_ok_and(|text| ends_with_word(text, "substituteAll"))
    {
        push_error_diag(
            path,
            node,
            "nix/no-substitute-all",
            "Avoid deprecated `substituteAll`; use `pkgs.replaceVars` instead",
            "Replace `substituteAll` with `pkgs.replaceVars`, which checks placeholder names.",
            out,
        );
    }
}

pub(super) fn check_use_import_toml_json(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let is_from_parser = node
        .child_by_field_name("function")
        .and_then(|func| func.utf8_text(source).ok())
        .is_some_and(|name| matches!(name, "builtins.fromTOML" | "builtins.fromJSON"));
    let wraps_read_file = node
        .child_by_field_name("argument")
        .filter(|arg| arg.kind() == "parenthesized_expression")
        .and_then(|arg| arg.child_by_field_name("expression"))
        .filter(|inner| inner.kind() == "apply_expression")
        .and_then(|inner| inner.child_by_field_name("function"))
        .and_then(|func| func.utf8_text(source).ok())
        == Some("builtins.readFile");
    if is_from_parser && wraps_read_file {
        push_error_diag(
            path,
            node,
            "nix/use-import-toml-json",
            "Use `lib.importTOML` or `lib.importJSON` instead of composing `readFile`",
            "Replace `builtins.fromTOML (builtins.readFile p)` with `lib.importTOML p`.",
            out,
        );
    }
}

fn is_derivation_builder_call(node: Node<'_>, source: &[u8]) -> bool {
    let mut cur = node;
    while cur.kind() == "apply_expression" {
        let Some(func) = cur.child_by_field_name("function") else {
            return false;
        };
        if matches!(func.kind(), "select_expression" | "variable_expression")
            && let Ok(text) = func.utf8_text(source)
            && DERIVATION_BUILDERS
                .iter()
                .any(|builder| ends_with_word(text, builder))
        {
            return true;
        }
        cur = func;
    }
    false
}

fn attrset_defines_key(attrset: Node<'_>, source: &[u8], key: &str) -> bool {
    let mut cursor = attrset.walk();
    for child in attrset.children(&mut cursor) {
        if child.kind() != "binding_set" {
            continue;
        }
        let mut inner = child.walk();
        for item in child.children(&mut inner) {
            match item.kind() {
                "binding" => {
                    if item
                        .child_by_field_name("attrpath")
                        .and_then(|n| n.utf8_text(source).ok())
                        == Some(key)
                    {
                        return true;
                    }
                }
                "inherit" | "inherit_from"
                    if item
                        .child_by_field_name("attrs")
                        .is_some_and(|attrs| inherit_contains_key(attrs, source, key)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

fn inherit_contains_key(inherit_node: Node<'_>, source: &[u8], key: &str) -> bool {
    let mut stack = vec![inherit_node];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "identifier" && cur.utf8_text(source).ok() == Some(key) {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn attrset_has_nested_attrset_binding(attrset: Node<'_>) -> bool {
    let mut cursor = attrset.walk();
    for child in attrset.children(&mut cursor) {
        if child.kind() != "binding_set" {
            continue;
        }
        let mut inner = child.walk();
        for item in child.children(&mut inner) {
            if item.kind() == "binding"
                && item
                    .child_by_field_name("expression")
                    .is_some_and(|expr| expr.kind() == "attrset_expression")
            {
                return true;
            }
        }
    }
    false
}
