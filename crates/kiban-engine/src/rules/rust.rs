//! Built-in `@std/rust` rules for parsed Rust syntax trees.

use kiban_core::diagnostic::{Diagnostic, TextEdit};
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::rust_scope::{
    has_test_attribute, is_in_rust_test_code, is_inside_dedent_macro, is_insta_inline_snapshot,
};
use kiban_syntax::rust_string::RustString;
use kiban_syntax::{Node, node_line_count, node_span};
use serde_json::Value;

use super::{pack_enabled, rule_enabled};

const RUST_PACKS: &[&str] = &[
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
    "rust-crate",
    "rust-workspace",
];

const PLACEHOLDER_SUFFIXES: &[&str] = &[
    "Kind", "Type", "Info", "Data", "Item", "Value", "Thing", "Helper", "Util", "Manager", "Misc",
];

const DEFAULT_MAX_EMBEDDED_LINES: usize = 20;
const DEFAULT_MAX_INLINE_TEST_LINES: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleSwitch {
    Off,
    On,
}

#[derive(Debug)]
pub(super) struct RustRules {
    no_escaped_quote: RuleSwitch,
    no_escaped_newline: RuleSwitch,
    no_bare_multiline_string: RuleSwitch,
    long_embedded_text: Option<usize>,
    placeholder_name: RuleSwitch,
    inline_test_module: Option<usize>,
    concat_macro: RuleSwitch,
}

impl RustRules {
    pub(super) fn from_plan(plan: &Plan) -> Self {
        if !pack_enabled(&plan.packs, RUST_PACKS) {
            return Self::disabled();
        }
        let max_embedded = read_usize_override(
            plan,
            "rust/long-embedded-text",
            "max_lines",
            DEFAULT_MAX_EMBEDDED_LINES,
        );
        let max_inline_tests = read_usize_override(
            plan,
            "rust/inline-test-module",
            "max_lines",
            DEFAULT_MAX_INLINE_TEST_LINES,
        );

        Self {
            no_escaped_quote: switch_for(plan, "rust/no-escaped-quote"),
            no_escaped_newline: switch_for(plan, "rust/no-escaped-newline"),
            no_bare_multiline_string: switch_for(plan, "rust/no-bare-multiline-string"),
            long_embedded_text: rule_enabled(&plan.disabled, "rust/long-embedded-text")
                .then_some(max_embedded),
            placeholder_name: switch_for(plan, "rust/placeholder-name"),
            inline_test_module: rule_enabled(&plan.disabled, "rust/inline-test-module")
                .then_some(max_inline_tests),
            concat_macro: switch_for(plan, "rust/concat-macro"),
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        matches!(self.no_escaped_quote, RuleSwitch::On)
            || matches!(self.no_escaped_newline, RuleSwitch::On)
            || matches!(self.no_bare_multiline_string, RuleSwitch::On)
            || self.long_embedded_text.is_some()
            || matches!(self.placeholder_name, RuleSwitch::On)
            || self.inline_test_module.is_some()
            || matches!(self.concat_macro, RuleSwitch::On)
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        match node.kind() {
            "string_literal" | "raw_string_literal" => {
                self.check_string_literal(path, node, source, out);
            }
            "struct_item" | "enum_item" | "type_item" => {
                if matches!(self.placeholder_name, RuleSwitch::On) {
                    check_placeholder_name(path, node, source, out);
                }
            }
            "mod_item" => {
                if let Some(limit) = self.inline_test_module {
                    check_inline_test_module(path, node, source, limit, out);
                }
            }
            "macro_invocation" => {
                if matches!(self.concat_macro, RuleSwitch::On) {
                    check_concat_macro(path, node, source, out);
                }
            }
            _ => {}
        }
    }

    fn disabled() -> Self {
        Self {
            no_escaped_quote: RuleSwitch::Off,
            no_escaped_newline: RuleSwitch::Off,
            no_bare_multiline_string: RuleSwitch::Off,
            long_embedded_text: None,
            placeholder_name: RuleSwitch::Off,
            inline_test_module: None,
            concat_macro: RuleSwitch::Off,
        }
    }

    fn check_string_literal(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let Some(lit) = RustString::from_node(node, source) else {
            return;
        };
        let span = node_span(node);

        if matches!(self.no_escaped_quote, RuleSwitch::On)
            && let Some(replacement) = lit.raw_quote_replacement()
        {
            out.push(Diagnostic {
                rule_id: "rust/no-escaped-quote".to_owned(),
                path: path.to_owned(),
                span,
                severity: Severity::Error,
                message: "string literal escapes double quotes instead of using a raw string"
                    .to_owned(),
                note: Some(r##"Use a raw string literal such as r#"..."#."##.to_owned()),
                fix: Some(TextEdit {
                    byte_start: span.byte_start,
                    byte_end: span.byte_end,
                    replacement,
                }),
            });
        }

        if matches!(self.no_escaped_newline, RuleSwitch::On) && lit.has_escaped_newline() {
            out.push(Diagnostic {
                rule_id: "rust/no-escaped-newline".to_owned(),
                path: path.to_owned(),
                span,
                severity: Severity::Error,
                message: "multiline string uses escaped \\n instead of readable lines".to_owned(),
                note: Some("Move fixtures to tests/fixtures/ or indent inside indoc!.".to_owned()),
                fix: None,
            });
        }

        let is_snapshot = is_insta_inline_snapshot(node, source);
        if matches!(self.no_bare_multiline_string, RuleSwitch::On)
            && !is_snapshot
            && lit.has_literal_newline()
        {
            let in_dedent = is_inside_dedent_macro(node, source);
            if !in_dedent || lit.has_column0_content_line() {
                out.push(Diagnostic {
                    rule_id: "rust/no-bare-multiline-string".to_owned(),
                    path: path.to_owned(),
                    span,
                    severity: Severity::Error,
                    message:
                        "multiline string must be indented in indoc!/dedent! or in a fixture file"
                            .to_owned(),
                    note: Some(
                        "Move test data into tests/fixtures/ or indent inside indoc!/dedent!."
                            .to_owned(),
                    ),
                    fix: None,
                });
            }
        }

        if let Some(limit) = self.long_embedded_text
            && !is_snapshot
            && lit.content_line_count() > limit
        {
            out.push(Diagnostic {
                rule_id: "rust/long-embedded-text".to_owned(),
                path: path.to_owned(),
                span,
                severity: Severity::Error,
                message: format!("embedded string literal exceeds {limit} lines"),
                note: Some("Move long text into src/assets/ or tests/fixtures/.".to_owned()),
                fix: None,
            });
        }
    }
}

fn check_placeholder_name(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if is_in_rust_test_code(path, node, source) {
        return;
    }
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let Ok(name) = name_node.utf8_text(source) else {
        return;
    };
    if PLACEHOLDER_SUFFIXES
        .iter()
        .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
    {
        out.push(Diagnostic {
            rule_id: "rust/placeholder-name".to_owned(),
            path: path.to_owned(),
            span: node_span(name_node),
            severity: Severity::Error,
            message: format!("type name {name:?} ends with a generic placeholder suffix"),
            note: Some("Name the type for what it represents in the domain.".to_owned()),
            fix: None,
        });
    }
}

fn check_inline_test_module(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    limit: usize,
    out: &mut Vec<Diagnostic>,
) {
    if node.child_by_field_name("body").is_none() || !has_test_attribute(node, source) {
        return;
    }
    let lines = node_line_count(node);
    if lines > limit {
        out.push(Diagnostic {
            rule_id: "rust/inline-test-module".to_owned(),
            path: path.to_owned(),
            span: node_span(node),
            severity: Severity::Error,
            message: format!("inline test module has {lines} lines (limit {limit})"),
            note: Some("Move the module into a sibling tests.rs file.".to_owned()),
            fix: None,
        });
    }
}

fn check_concat_macro(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(mac) = node.child_by_field_name("macro") else {
        return;
    };
    let Ok(name) = mac.utf8_text(source) else {
        return;
    };
    if name.rsplit("::").next() != Some("concat") {
        return;
    }
    if let Ok(full_text) = node.utf8_text(source)
        && (full_text.contains("OUT_DIR") || full_text.contains("CARGO_MANIFEST_DIR"))
    {
        return;
    }
    out.push(Diagnostic {
        rule_id: "rust/concat-macro".to_owned(),
        path: path.to_owned(),
        span: node_span(node),
        severity: Severity::Error,
        message: "concat! joins strings inline instead of using indoc! or formatdoc!".to_owned(),
        note: Some("Replace concat! with indoc!, formatdoc!, or a fixture file.".to_owned()),
        fix: None,
    });
}

fn switch_for(plan: &Plan, id: &str) -> RuleSwitch {
    if rule_enabled(&plan.disabled, id) {
        RuleSwitch::On
    } else {
        RuleSwitch::Off
    }
}

fn read_usize_override(plan: &Plan, rule_id: &str, key: &str, default: usize) -> usize {
    plan.overrides
        .get(rule_id)
        .and_then(|val| val.get(key))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(default)
}
