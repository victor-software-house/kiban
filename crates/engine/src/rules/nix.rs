mod parity;

use kiban_core::{
    diagnostic::Diagnostic,
    pack::NIX_PACKS,
    plan::{Plan, Severity},
};
use kiban_syntax::{Node, node_span};

use self::parity::{
    check_no_bare_dot_src, check_no_impure_nixpkgs_import, check_no_inline_derivation_in_list,
    check_no_nested_shallow_update, check_no_substitute_all, check_use_import_toml_json,
};
use super::{RuleSwitch, pack_enabled, push_error_diag, switch_for};
use crate::checks::text_edit_for_span;

const SHELL_PHASE_ATTRS: &[&str] = &[
    "preUnpack",
    "postUnpack",
    "prePatch",
    "postPatch",
    "preConfigure",
    "postConfigure",
    "preBuild",
    "postBuild",
    "preCheck",
    "postCheck",
    "preInstall",
    "postInstall",
    "preFixup",
    "postFixup",
    "preDist",
    "postDist",
    "unpackPhase",
    "patchPhase",
    "configurePhase",
    "buildPhase",
    "checkPhase",
    "installPhase",
    "fixupPhase",
    "distPhase",
    "buildCommand",
    "extraCommands",
];

#[derive(Debug)]
pub(super) struct NixRules {
    escaped_quote: RuleSwitch,
    inline_shell: RuleSwitch,
    parent_path: RuleSwitch,
    bare_dot_src: RuleSwitch,
    impure_nixpkgs_import: RuleSwitch,
    inline_derivation_in_list: RuleSwitch,
    lookup_path: RuleSwitch,
    nested_shallow_update: RuleSwitch,
    no_rec: RuleSwitch,
    substitute_all: RuleSwitch,
    unquoted_url: RuleSwitch,
    no_with: RuleSwitch,
    use_import_toml_json: RuleSwitch,
}

impl NixRules {
    pub(super) fn from_plan(plan: &Plan) -> Self {
        if !pack_enabled(&plan.packs, NIX_PACKS) {
            return Self::disabled();
        }
        Self {
            escaped_quote: switch_for(plan, "nix/no-escaped-quote"),
            inline_shell: switch_for(plan, "nix/no-inline-shell"),
            parent_path: switch_for(plan, "nix/no-parent-path"),
            bare_dot_src: switch_for(plan, "nix/no-bare-dot-src"),
            impure_nixpkgs_import: switch_for(plan, "nix/no-impure-nixpkgs-import"),
            inline_derivation_in_list: switch_for(plan, "nix/no-inline-derivation-in-list"),
            lookup_path: switch_for(plan, "nix/no-lookup-path"),
            nested_shallow_update: switch_for(plan, "nix/no-nested-shallow-update"),
            no_rec: switch_for(plan, "nix/no-rec"),
            substitute_all: switch_for(plan, "nix/no-substitute-all"),
            unquoted_url: switch_for(plan, "nix/no-unquoted-url"),
            no_with: switch_for(plan, "nix/no-with"),
            use_import_toml_json: switch_for(plan, "nix/use-import-toml-json"),
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        matches!(self.escaped_quote, RuleSwitch::On)
            || matches!(self.inline_shell, RuleSwitch::On)
            || matches!(self.parent_path, RuleSwitch::On)
            || matches!(self.bare_dot_src, RuleSwitch::On)
            || matches!(self.impure_nixpkgs_import, RuleSwitch::On)
            || matches!(self.inline_derivation_in_list, RuleSwitch::On)
            || matches!(self.lookup_path, RuleSwitch::On)
            || matches!(self.nested_shallow_update, RuleSwitch::On)
            || matches!(self.no_rec, RuleSwitch::On)
            || matches!(self.substitute_all, RuleSwitch::On)
            || matches!(self.unquoted_url, RuleSwitch::On)
            || matches!(self.no_with, RuleSwitch::On)
            || matches!(self.use_import_toml_json, RuleSwitch::On)
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        match node.kind() {
            "string_expression" if matches!(self.escaped_quote, RuleSwitch::On) => {
                check_no_escaped_quote(path, node, source, out);
            }
            "apply_expression" => {
                if matches!(self.inline_shell, RuleSwitch::On) {
                    check_inline_shell_apply(path, node, source, out);
                }
                if matches!(self.impure_nixpkgs_import, RuleSwitch::On) {
                    check_no_impure_nixpkgs_import(path, node, source, out);
                }
                if matches!(self.substitute_all, RuleSwitch::On) {
                    check_no_substitute_all(path, node, source, out);
                }
                if matches!(self.use_import_toml_json, RuleSwitch::On) {
                    check_use_import_toml_json(path, node, source, out);
                }
            }
            "binding" => {
                if matches!(self.inline_shell, RuleSwitch::On) {
                    check_inline_shell_binding(path, node, source, out);
                }
                if matches!(self.bare_dot_src, RuleSwitch::On) {
                    check_no_bare_dot_src(path, node, source, out);
                }
            }
            "path_expression" if matches!(self.parent_path, RuleSwitch::On) => {
                check_no_parent_path(path, node, source, out);
            }
            "parenthesized_expression"
                if matches!(self.inline_derivation_in_list, RuleSwitch::On) =>
            {
                check_no_inline_derivation_in_list(path, node, source, out);
            }
            "spath_expression" if matches!(self.lookup_path, RuleSwitch::On) => {
                push_error_diag(
                    path,
                    node,
                    "nix/no-lookup-path",
                    "Avoid `<...>` lookup paths in Nix expressions",
                    "Use pinned flake inputs instead of `$NIX_PATH` lookup paths.",
                    out,
                );
            }
            "binary_expression" if matches!(self.nested_shallow_update, RuleSwitch::On) => {
                check_no_nested_shallow_update(path, node, source, out);
            }
            "rec_attrset_expression" if matches!(self.no_rec, RuleSwitch::On) => {
                push_error_diag(
                    path,
                    node,
                    "nix/no-rec",
                    "Avoid recursive attribute sets (`rec { ... }`) in Nix",
                    "Use `let ... in { ... }` or a `finalAttrs:` function instead of `rec`.",
                    out,
                );
            }
            "uri_expression" if matches!(self.unquoted_url, RuleSwitch::On) => {
                push_error_diag(
                    path,
                    node,
                    "nix/no-unquoted-url",
                    "Quote URLs in Nix expressions instead of using bare URIs",
                    r#"Wrap URLs in double quotes, for example `"https://example.com"`."#,
                    out,
                );
            }
            "with_expression" if matches!(self.no_with, RuleSwitch::On) => {
                push_error_diag(
                    path,
                    node,
                    "nix/no-with",
                    "Avoid `with` scopes in Nix expressions",
                    "Reference `pkgs.<attr>` directly or use `builtins.attrValues { inherit (pkgs) ...; }`.",
                    out,
                );
            }
            _ => {}
        }
    }

    fn disabled() -> Self {
        Self {
            escaped_quote: RuleSwitch::Off,
            inline_shell: RuleSwitch::Off,
            parent_path: RuleSwitch::Off,
            bare_dot_src: RuleSwitch::Off,
            impure_nixpkgs_import: RuleSwitch::Off,
            inline_derivation_in_list: RuleSwitch::Off,
            lookup_path: RuleSwitch::Off,
            nested_shallow_update: RuleSwitch::Off,
            no_rec: RuleSwitch::Off,
            substitute_all: RuleSwitch::Off,
            unquoted_url: RuleSwitch::Off,
            no_with: RuleSwitch::Off,
            use_import_toml_json: RuleSwitch::Off,
        }
    }
}

fn check_no_escaped_quote(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(parts) = inspect_nix_string_parts(node, source) else {
        return;
    };

    let span = node_span(node);
    let fix = parts
        .indented_replacement
        .map(|replacement| text_edit_for_span(span, replacement));

    out.push(Diagnostic {
        rule_id: "nix/no-escaped-quote".to_owned(),
        path: path.to_owned(),
        span,
        severity: Severity::Error,
        message: "Double-quoted Nix string escapes quotes instead of using an indented string"
            .to_owned(),
        note: Some(
            "Use a Nix ''...'' indented string literal instead of escaping quotes.".to_owned(),
        ),
        fix,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    });
}

struct NixStringMatch {
    indented_replacement: Option<String>,
}

fn inspect_nix_string_parts(node: Node<'_>, source: &[u8]) -> Option<NixStringMatch> {
    let mut saw_escaped_quote = false;
    let mut can_rewrite = true;
    let mut rebuilt = String::new();
    let mut cursor = node.walk();

    for child in node.children(&mut cursor) {
        let Ok(piece) = child.utf8_text(source) else {
            return None;
        };
        match child.kind() {
            r#"""# => {}
            "interpolation" => {
                rebuilt.push_str(piece);
            }
            "escape_sequence" if piece == r#"\""# => {
                saw_escaped_quote = true;
                rebuilt.push('"');
            }
            "escape_sequence" => return None,
            "string_fragment" => {
                if !append_unescaped_fragment(piece, &mut saw_escaped_quote, &mut rebuilt) {
                    return None;
                }
                if piece.contains('\n') || piece.contains('\r') || piece.contains("''") {
                    can_rewrite = false;
                }
            }
            _ => {
                can_rewrite = false;
                rebuilt.push_str(piece);
            }
        }
    }

    if !saw_escaped_quote {
        return None;
    }

    if rebuilt.starts_with([' ', '\t']) || rebuilt.ends_with('\'') {
        can_rewrite = false;
    }

    let indented_replacement = can_rewrite.then(|| format!("''{rebuilt}''"));
    Some(NixStringMatch {
        indented_replacement,
    })
}

fn append_unescaped_fragment(
    piece: &str,
    saw_escaped_quote: &mut bool,
    rebuilt: &mut String,
) -> bool {
    let mut chars = piece.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if chars.next() == Some('"') {
                *saw_escaped_quote = true;
                rebuilt.push('"');
                continue;
            }
            return false;
        }
        rebuilt.push(ch);
    }
    true
}

fn check_inline_shell_apply(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let (Some(func), Some(arg)) = (
        node.child_by_field_name("function"),
        node.child_by_field_name("argument"),
    ) else {
        return;
    };

    let is_write_shell_script = is_multiline_nix_string(arg, source)
        && func.kind() == "apply_expression"
        && func
            .child_by_field_name("function")
            .and_then(|inner_fn| inner_fn.utf8_text(source).ok())
            .is_some_and(|name| {
                ends_with_word(name, "writeShellScript")
                    || ends_with_word(name, "writeShellScriptBin")
            });
    let is_write_shell_app = func
        .utf8_text(source)
        .is_ok_and(|name| ends_with_word(name, "writeShellApplication"))
        && arg.kind() == "attrset_expression"
        && attrset_has_multiline_text_binding(arg, source);
    let is_run_command = is_multiline_nix_string(arg, source)
        && func.kind() == "apply_expression"
        && func
            .child_by_field_name("function")
            .filter(|mid_fn| mid_fn.kind() == "apply_expression")
            .and_then(|mid_fn| mid_fn.child_by_field_name("function"))
            .and_then(|base_fn| base_fn.utf8_text(source).ok())
            .is_some_and(|name| {
                ends_with_word(name, "runCommand")
                    || ends_with_word(name, "runCommandLocal")
                    || ends_with_word(name, "runCommandCC")
                    || ends_with_word(name, "runCommandNoCC")
            });

    if is_write_shell_script || is_write_shell_app || is_run_command {
        push_inline_shell_diag(path, node, out);
    }
}

fn check_inline_shell_binding(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    if let (Some(attrpath), Some(expr)) = (
        node.child_by_field_name("attrpath"),
        node.child_by_field_name("expression"),
    ) && let Ok(name) = attrpath.utf8_text(source)
        && SHELL_PHASE_ATTRS.contains(&name)
        && is_multiline_nix_string(expr, source)
    {
        push_inline_shell_diag(path, node, out);
    }
}

fn push_inline_shell_diag(path: &str, node: Node<'_>, out: &mut Vec<Diagnostic>) {
    out.push(Diagnostic {
        rule_id: "nix/no-inline-shell".to_owned(),
        path: path.to_owned(),
        span: node_span(node),
        severity: Severity::Error,
        message: "Multi-line shell script embedded inside a Nix expression".to_owned(),
        note: Some(
            "Move the script to a standalone .sh file loaded with builtins.readFile.".to_owned(),
        ),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    });
}

fn check_no_parent_path(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Ok(text) = node.utf8_text(source) else {
        return;
    };
    if text.split('/').any(|seg| seg == "..") {
        out.push(Diagnostic {
            rule_id: "nix/no-parent-path".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: "Nix path climbs a parent directory with ..".to_owned(),
            note: Some("Anchor paths from repoRoot = ./. in flake.nix instead of ../.".to_owned()),
            fix: None,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
}

fn attrset_has_multiline_text_binding(attrset: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![attrset];
    while let Some(node) = stack.pop() {
        if node.kind() == "binding"
            && let Some(attrpath) = node.child_by_field_name("attrpath")
            && attrpath.utf8_text(source).ok() == Some("text")
            && let Some(expr) = node.child_by_field_name("expression")
            && is_multiline_nix_string(expr, source)
        {
            return true;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn is_multiline_nix_string(node: Node<'_>, source: &[u8]) -> bool {
    matches!(
        node.kind(),
        "indented_string_expression" | "string_expression"
    ) && node.utf8_text(source).is_ok_and(|text| text.contains('\n'))
}

pub(super) fn ends_with_word(text: &str, suffix: &str) -> bool {
    let Some(prefix) = text.strip_suffix(suffix) else {
        return false;
    };
    prefix
        .chars()
        .next_back()
        .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
}
