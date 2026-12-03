use kiban_core::diagnostic::{Diagnostic, TextEdit};
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::{Node, node_span};

use super::{pack_enabled, rule_enabled};

const NIX_PACKS: &[&str] = &["@std/nix", "nix"];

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleSwitch {
    Off,
    On,
}

#[derive(Debug)]
pub(super) struct NixRules {
    escaped_quote: RuleSwitch,
    inline_shell: RuleSwitch,
    parent_path: RuleSwitch,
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
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        matches!(self.escaped_quote, RuleSwitch::On)
            || matches!(self.inline_shell, RuleSwitch::On)
            || matches!(self.parent_path, RuleSwitch::On)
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
            "apply_expression" if matches!(self.inline_shell, RuleSwitch::On) => {
                check_inline_shell_apply(path, node, source, out);
            }
            "binding" if matches!(self.inline_shell, RuleSwitch::On) => {
                check_inline_shell_binding(path, node, source, out);
            }
            "path_expression" if matches!(self.parent_path, RuleSwitch::On) => {
                check_no_parent_path(path, node, source, out);
            }
            _ => {}
        }
    }

    fn disabled() -> Self {
        Self {
            escaped_quote: RuleSwitch::Off,
            inline_shell: RuleSwitch::Off,
            parent_path: RuleSwitch::Off,
        }
    }
}

fn check_no_escaped_quote(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(parts) = inspect_nix_string_parts(node, source) else {
        return;
    };

    let span = node_span(node);
    let fix = parts.indented_replacement.map(|replacement| TextEdit {
        byte_start: span.byte_start,
        byte_end: span.byte_end,
        replacement,
    });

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
            "escape_sequence" => {
                if piece == r#"\""# {
                    saw_escaped_quote = true;
                    rebuilt.push('"');
                } else {
                    return None;
                }
            }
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
    let bytes = piece.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'\\' {
            let Some(&next) = bytes.get(idx + 1) else {
                return false;
            };
            if next == b'"' {
                *saw_escaped_quote = true;
                rebuilt.push('"');
                idx += 2;
                continue;
            }
            return false;
        }
        let Some(ch) = piece[idx..].chars().next() else {
            return false;
        };
        rebuilt.push(ch);
        idx += ch.len_utf8();
    }
    true
}

fn check_inline_shell_apply(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    let Some(arg) = node.child_by_field_name("argument") else {
        return;
    };

    if is_multiline_nix_string(arg, source)
        && func.kind() == "apply_expression"
        && let Some(inner_fn) = func.child_by_field_name("function")
        && let Ok(name) = inner_fn.utf8_text(source)
        && (ends_with_word(name, "writeShellScript") || ends_with_word(name, "writeShellScriptBin"))
    {
        push_inline_shell_diag(path, node, out);
        return;
    }

    if let Ok(name) = func.utf8_text(source)
        && ends_with_word(name, "writeShellApplication")
        && arg.kind() == "attrset_expression"
        && attrset_has_multiline_text_binding(arg, source)
    {
        push_inline_shell_diag(path, node, out);
        return;
    }

    if is_multiline_nix_string(arg, source)
        && func.kind() == "apply_expression"
        && let Some(mid_fn) = func.child_by_field_name("function")
        && mid_fn.kind() == "apply_expression"
        && let Some(base_fn) = mid_fn.child_by_field_name("function")
        && let Ok(name) = base_fn.utf8_text(source)
        && (ends_with_word(name, "runCommand")
            || ends_with_word(name, "runCommandLocal")
            || ends_with_word(name, "runCommandCC")
            || ends_with_word(name, "runCommandNoCC"))
    {
        push_inline_shell_diag(path, node, out);
    }
}

fn check_inline_shell_binding(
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
    let Ok(name) = attrpath.utf8_text(source) else {
        return;
    };
    if SHELL_PHASE_ATTRS.contains(&name) && is_multiline_nix_string(expr, source) {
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

fn ends_with_word(text: &str, suffix: &str) -> bool {
    let Some(prefix) = text.strip_suffix(suffix) else {
        return false;
    };
    prefix
        .chars()
        .next_back()
        .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
}

fn switch_for(plan: &Plan, id: &str) -> RuleSwitch {
    if rule_enabled(&plan.disabled, id) {
        RuleSwitch::On
    } else {
        RuleSwitch::Off
    }
}
