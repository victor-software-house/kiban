//! Native `@std/swift` pattern rules (`10` template parity checks).

mod strings;

use globset::GlobSet;
use kiban_core::{diagnostic::Diagnostic, error::KibanError, pack::SWIFT_PACKS, plan::Plan};
use kiban_syntax::Node;
use serde::Deserialize;

use self::strings::{
    check_long_embedded_text, check_no_escaped_newline_call, check_no_escaped_newline_literal,
    check_no_escaped_quote, check_no_literal_line_join,
};
use super::{RuleSwitch, pack_enabled, push_error_diag, rule_enabled, switch_for};
use crate::{checks::parse_rule_config, files::compile_glob_set};

const DEFAULT_SWIFT_MAX_EMBEDDED_LINES: usize = 20;

const PLACEHOLDER_SUFFIXES: &[&str] = &[
    "Kind", "Type", "Info", "Data", "Item", "Value", "Thing", "Helper", "Util", "Manager", "Misc",
];

const PLACEHOLDER_EXEMPT: &[&str] = &["Metadata", "DataSource", "Data"];

const DEFAULT_FATAL_ERROR_IGNORES: &[&str] = &["**/Tests/**", "**/Benchmarks/**"];

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwiftMaxLinesOptions {
    max_lines: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwiftFatalErrorOptions {
    #[serde(default)]
    ignore_globs: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SwiftPlaceholderOptions {
    #[serde(default)]
    allow: Vec<String>,
}

#[derive(Debug)]
pub(super) struct SwiftRules {
    if_else_enum_chain: RuleSwitch,
    long_embedded_text: Option<usize>,
    no_escaped_newline: RuleSwitch,
    no_escaped_quote: RuleSwitch,
    no_fatal_error: Option<GlobSet>,
    no_force_cast: RuleSwitch,
    no_legacy_lock: RuleSwitch,
    no_literal_line_join: RuleSwitch,
    placeholder_name: Option<Vec<String>>,
    switch_case_if_else: RuleSwitch,
}

impl SwiftRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        if !pack_enabled(&plan.packs, SWIFT_PACKS) {
            return Ok(Self::disabled());
        }
        let max_embedded =
            parse_rule_config::<SwiftMaxLinesOptions>(plan, "swift/long-embedded-text")?
                .max_lines
                .unwrap_or(DEFAULT_SWIFT_MAX_EMBEDDED_LINES);
        let no_fatal_error = if rule_enabled(&plan.disabled, "swift/no-fatal-error") {
            let opts: SwiftFatalErrorOptions = parse_rule_config(plan, "swift/no-fatal-error")?;
            let globs = if opts.ignore_globs.is_empty() {
                DEFAULT_FATAL_ERROR_IGNORES
                    .iter()
                    .map(|g| (*g).to_owned())
                    .collect()
            } else {
                opts.ignore_globs
            };
            Some(compile_glob_set(&globs)?)
        } else {
            None
        };
        let placeholder_name = if rule_enabled(&plan.disabled, "swift/placeholder-name") {
            let opts: SwiftPlaceholderOptions = parse_rule_config(plan, "swift/placeholder-name")?;
            Some(opts.allow)
        } else {
            None
        };

        Ok(Self {
            if_else_enum_chain: switch_for(plan, "swift/if-else-enum-chain"),
            long_embedded_text: rule_enabled(&plan.disabled, "swift/long-embedded-text")
                .then_some(max_embedded),
            no_escaped_newline: switch_for(plan, "swift/no-escaped-newline"),
            no_escaped_quote: switch_for(plan, "swift/no-escaped-quote"),
            no_fatal_error,
            no_force_cast: switch_for(plan, "swift/no-force-cast"),
            no_legacy_lock: switch_for(plan, "swift/no-legacy-lock"),
            no_literal_line_join: switch_for(plan, "swift/no-literal-line-join"),
            placeholder_name,
            switch_case_if_else: switch_for(plan, "swift/switch-case-if-else"),
        })
    }

    pub(super) const fn is_active(&self) -> bool {
        matches!(self.if_else_enum_chain, RuleSwitch::On)
            || self.long_embedded_text.is_some()
            || matches!(self.no_escaped_newline, RuleSwitch::On)
            || matches!(self.no_escaped_quote, RuleSwitch::On)
            || self.no_fatal_error.is_some()
            || matches!(self.no_force_cast, RuleSwitch::On)
            || matches!(self.no_legacy_lock, RuleSwitch::On)
            || matches!(self.no_literal_line_join, RuleSwitch::On)
            || self.placeholder_name.is_some()
            || matches!(self.switch_case_if_else, RuleSwitch::On)
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        match node.kind() {
            "if_statement" if matches!(self.if_else_enum_chain, RuleSwitch::On) => {
                check_if_else_enum_chain(path, node, source, out);
            }
            "multi_line_string_literal" | "raw_string_literal" => {
                if let Some(limit) = self.long_embedded_text {
                    check_long_embedded_text(path, node, source, limit, out);
                }
            }
            "line_string_literal" => {
                if matches!(self.no_escaped_quote, RuleSwitch::On) {
                    check_no_escaped_quote(path, node, source, out);
                }
                if matches!(self.no_escaped_newline, RuleSwitch::On) {
                    check_no_escaped_newline_literal(path, node, source, out);
                }
            }
            "call_expression" => {
                if let Some(ignores) = &self.no_fatal_error
                    && !ignores.is_match(path)
                {
                    check_no_fatal_error(path, node, source, out);
                }
                if matches!(self.no_legacy_lock, RuleSwitch::On) {
                    check_no_legacy_lock(path, node, source, out);
                }
                if matches!(self.no_escaped_newline, RuleSwitch::On) {
                    check_no_escaped_newline_call(path, node, source, out);
                }
                if matches!(self.no_literal_line_join, RuleSwitch::On) {
                    check_no_literal_line_join(path, node, source, out);
                }
            }
            "as_expression" if matches!(self.no_force_cast, RuleSwitch::On) => {
                check_no_force_cast(path, node, source, out);
            }
            "type_identifier" | "simple_identifier" => {
                if let Some(allow) = &self.placeholder_name {
                    check_placeholder_name(path, node, source, allow, out);
                }
            }
            "switch_entry" if matches!(self.switch_case_if_else, RuleSwitch::On) => {
                check_switch_case_if_else(path, node, source, out);
            }
            _ => {}
        }
    }

    const fn disabled() -> Self {
        Self {
            if_else_enum_chain: RuleSwitch::Off,
            long_embedded_text: None,
            no_escaped_newline: RuleSwitch::Off,
            no_escaped_quote: RuleSwitch::Off,
            no_fatal_error: None,
            no_force_cast: RuleSwitch::Off,
            no_legacy_lock: RuleSwitch::Off,
            no_literal_line_join: RuleSwitch::Off,
            placeholder_name: None,
            switch_case_if_else: RuleSwitch::Off,
        }
    }
}

fn check_if_else_enum_chain(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let Some(else_if) = node
        .parent()
        .is_none_or(|p| p.kind() != "if_statement")
        .then(|| direct_child_with_node_name(node, "if_statement"))
        .flatten()
    else {
        return;
    };
    let same_enum_eq = matches!(
        (enum_eq_lhs(node, source), enum_eq_lhs(else_if, source)),
        (Some(a), Some(b)) if a == b
    );
    let both_if_case = has_case_condition(node, source) && has_case_condition(else_if, source);
    if same_enum_eq || both_if_case {
        push_error_diag(
            path,
            node,
            "swift/if-else-enum-chain",
            "Replace if/else-if chain over enum cases with a switch statement",
            "Rewrite as an exhaustive `switch` so the compiler flags missing enum cases.",
            out,
        );
    }
}

fn enum_eq_lhs<'a>(if_node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let cond = if_node
        .child_by_field_name("condition")
        .filter(|c| c.kind() == "equality_expression")
        .filter(|c| {
            c.child_by_field_name("op")
                .and_then(|o| o.utf8_text(source).ok())
                == Some("==")
        })?;
    cond.child_by_field_name("rhs").filter(|rhs| {
        rhs.kind() == "prefix_expression"
            && rhs
                .child_by_field_name("operation")
                .and_then(|o| o.utf8_text(source).ok())
                == Some(".")
    })?;
    cond.child_by_field_name("lhs")?.utf8_text(source).ok()
}

fn has_case_condition(if_node: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = if_node.walk();
    if_node
        .children_by_field_name("condition", &mut cursor)
        .any(|c| c.utf8_text(source).ok() == Some("case"))
}

fn check_no_fatal_error(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if direct_child_with_node_name(node, "simple_identifier")
        .and_then(|id| id.utf8_text(source).ok())
        .is_some_and(|name| matches!(name, "fatalError" | "preconditionFailure"))
    {
        push_error_diag(
            path,
            node,
            "swift/no-fatal-error",
            "Avoid fatalError or preconditionFailure in production Swift code",
            "Throw a typed error, return Optional, or encode the invariant in the type system.",
            out,
        );
    }
}

fn check_no_force_cast(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if direct_child_with_node_name(node, "as_operator").and_then(|op| op.utf8_text(source).ok())
        == Some("as!")
    {
        push_error_diag(
            path,
            node,
            "swift/no-force-cast",
            "Avoid force cast (as!); handle the type check safely",
            "Replace `value as! Target` with `guard let target = value as? Target else`.",
            out,
        );
    }
}

fn check_no_legacy_lock(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    if direct_child_with_node_name(node, "simple_identifier")
        .and_then(|id| id.utf8_text(source).ok())
        .is_some_and(|name| matches!(name, "NSLock" | "NSRecursiveLock" | "os_unfair_lock"))
    {
        push_error_diag(
            path,
            node,
            "swift/no-legacy-lock",
            "Prefer Synchronization.Mutex or an actor over NSLock or os_unfair_lock",
            "Use Swift 6 `Synchronization.Mutex` or an `actor` for isolation.",
            out,
        );
    }
}

fn check_placeholder_name(
    path: &str,
    node: Node<'_>,
    source: &[u8],
    allow: &[String],
    out: &mut Vec<Diagnostic>,
) {
    if is_declared_swift_name(node, source)
        && let Ok(name) = node.utf8_text(source)
        && !PLACEHOLDER_EXEMPT.contains(&name)
        && !allow.iter().any(|a| a == name)
        && has_placeholder_word(name)
    {
        push_error_diag(
            path,
            node,
            "swift/placeholder-name",
            &format!("Declared Swift name {name:?} uses a placeholder word"),
            "Name the type, property, enum case, or function after its domain role.",
            out,
        );
    }
}

fn is_declared_swift_name(node: Node<'_>, source: &[u8]) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match (node.kind(), parent.kind()) {
        (
            "type_identifier",
            "class_declaration" | "protocol_declaration" | "typealias_declaration",
        )
        | ("simple_identifier", "enum_entry") => parent.child_by_field_name("name") == Some(node),
        ("simple_identifier", "function_declaration") => {
            parent.child_by_field_name("name") == Some(node) && !has_swift_test_attr(parent, source)
        }
        ("simple_identifier", "pattern") => {
            parent.child_by_field_name("bound_identifier") == Some(node)
                && parent.parent().is_some_and(|prop| {
                    prop.kind() == "property_declaration"
                        && prop.child_by_field_name("name") == Some(parent)
                        && prop.parent().is_some_and(|body| {
                            matches!(
                                body.kind(),
                                "class_body" | "enum_class_body" | "protocol_body"
                            )
                        })
                })
        }
        _ => false,
    }
}

fn has_swift_test_attr(fn_node: Node<'_>, source: &[u8]) -> bool {
    let Some(mods) = direct_child_with_node_name(fn_node, "modifiers") else {
        return false;
    };
    let mut stack = vec![mods];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "attribute"
            && cur
                .utf8_text(source)
                .is_ok_and(|t| t == "@Test" || t.starts_with("@Test(") || t.starts_with("@Test "))
        {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}

fn has_placeholder_word(name: &str) -> bool {
    let stem = name.strip_suffix('s').unwrap_or(name);
    for suffix in PLACEHOLDER_SUFFIXES {
        let matches_pascal = stem.strip_suffix(suffix).is_some_and(|prefix| {
            prefix.is_empty()
                || prefix
                    .as_bytes()
                    .last()
                    .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });
        let lower = suffix.to_ascii_lowercase();
        let matches_snake = stem
            .strip_suffix(lower.as_str())
            .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('_'));
        if matches_pascal || matches_snake {
            return true;
        }
    }
    false
}

fn check_switch_case_if_else(path: &str, node: Node<'_>, source: &[u8], out: &mut Vec<Diagnostic>) {
    let mut cursor = node.walk();
    let has_guard_or_multi = node
        .children(&mut cursor)
        .any(|child| matches!(child.utf8_text(source).ok(), Some("where" | ",")));
    let Some(only) = (direct_child_with_node_name(node, "switch_pattern").is_some()
        && !has_guard_or_multi)
        .then(|| direct_child_with_node_name(node, "statements"))
        .flatten()
        .and_then(|stmts| {
            let mut st_cursor = stmts.walk();
            let mut meaningful = stmts
                .named_children(&mut st_cursor)
                .filter(|n| !matches!(n.kind(), "comment" | "multiline_comment"));
            let first = meaningful.next()?;
            meaningful.next().is_none().then_some(first)
        })
        .filter(|only| only.kind() == "if_statement")
    else {
        return;
    };
    let mut if_cursor = only.walk();
    let has_else = only
        .children(&mut if_cursor)
        .any(|c| c.utf8_text(source).ok() == Some("else"));
    let has_else_if = direct_child_with_node_name(only, "if_statement").is_some();
    let has_binding = only
        .child_by_field_name("condition")
        .is_some_and(|c| c.kind() == "value_binding_pattern");
    if has_else && !has_else_if && !has_binding {
        push_error_diag(
            path,
            node,
            "swift/switch-case-if-else",
            "Flatten top-level if/else inside an unguarded switch case into a where guard",
            "Write `case .foo where cond: ... case .foo: ...` instead of nesting if/else.",
            out,
        );
    }
}

fn direct_child_with_node_name<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|c| c.kind() == kind)
}
