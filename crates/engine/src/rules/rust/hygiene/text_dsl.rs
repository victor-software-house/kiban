//! Native `@std/rust` rules for declarative text macros and builders
//! (`rust/no-format-in-text-dsl` and `rust/no-imperative-text-builder`).

use bok::Defaults;
use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{Plan, Severity},
};
use kiban_syntax::Node;
use serde::Deserialize;

use super::{ResolvedRule, compact_text, emit_diag, resolve_rule_config};

pub(super) const NO_FORMAT_IN_TEXT_DSL_RULE: &str = "rust/no-format-in-text-dsl";
pub(super) const NO_IMPERATIVE_TEXT_BUILDER_RULE: &str = "rust/no-imperative-text-builder";

const FORMAT_IN_TEXT_DSL_MSG: &str =
    "avoid format!(...) in text!/doc!/skill!/topic! or Text::plain; use #(expr)";
const FORMAT_IN_TEXT_DSL_NOTE: &str = r#"Splice Display values inline in reading order with #(expr) inside coalesced role blocks such as code { #(path) ":" #(line) ":" #(col) }."#;

const IMPERATIVE_TEXT_BUILDER_MSG: &str =
    "mutable Text/Document/List builder; prefer declarative text! or doc!";
const IMPERATIVE_TEXT_BUILDER_NOTE: &str = "Replace imperative `let mut buf = Text::new()...;` or `let mut doc = Document::new()...;` mutation chains with declarative `text! { ... }` or `doc! { ... }` blocks using `@if`, `@for`, `@match`, and `#(expr)`.";

#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_text_dsl_defaults.toml",
    section = "format_in_text_dsl"
))]
#[serde(default, deny_unknown_fields)]
struct FormatInTextDslDefaults {
    macros: Vec<String>,
    plain_fns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Defaults, Deserialize)]
#[bok(defaults(
    file = "src/assets/rust_text_dsl_defaults.toml",
    section = "imperative_text_builder"
))]
#[serde(default, deny_unknown_fields)]
struct ImperativeTextBuilderDefaults {
    constructors: Vec<String>,
}

/// Compiled native Rust text macro and builder rules.
#[derive(Debug)]
pub(super) struct TextDslRules {
    no_format_in_text_dsl: Option<ResolvedRule<FormatInTextDslDefaults>>,
    no_imperative_text_builder: Option<ResolvedRule<ImperativeTextBuilderDefaults>>,
}

impl TextDslRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        Ok(Self {
            no_format_in_text_dsl: resolve_rule_config(
                plan,
                NO_FORMAT_IN_TEXT_DSL_RULE,
                Severity::Error,
            )?,
            no_imperative_text_builder: resolve_rule_config(
                plan,
                NO_IMPERATIVE_TEXT_BUILDER_RULE,
                Severity::Warn,
            )?,
        })
    }

    pub(super) const fn disabled() -> Self {
        Self {
            no_format_in_text_dsl: None,
            no_imperative_text_builder: None,
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.no_format_in_text_dsl.is_some() || self.no_imperative_text_builder.is_some()
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        match node.kind() {
            "macro_invocation" => {
                if let Some(rule) = &self.no_format_in_text_dsl {
                    check_format_in_text_macro(rule, path, node, source, out);
                }
            }
            "call_expression" => {
                if let Some(rule) = &self.no_format_in_text_dsl {
                    check_format_in_plain_call(rule, path, node, source, out);
                }
            }
            "let_declaration" => {
                if let Some(rule) = &self.no_imperative_text_builder {
                    check_no_imperative_text_builder(rule, path, node, source, out);
                }
            }
            _ => {}
        }
    }
}

fn check_format_in_text_macro(
    rule: &ResolvedRule<FormatInTextDslDefaults>,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let macro_ok = node
        .child_by_field_name("macro")
        .and_then(|mac| compact_text(mac, source))
        .is_some_and(|name| {
            rule.options
                .macros
                .iter()
                .any(|target| matches_qualified_suffix(&name, target))
        });
    let has_format = macro_ok && {
        let mut cursor = node.walk();
        node.children(&mut cursor)
            .find(|child| child.kind() == "token_tree")
            .is_some_and(|tree| token_tree_contains_format_bang(tree, source))
    };
    if has_format {
        emit_diag(
            path,
            node,
            NO_FORMAT_IN_TEXT_DSL_RULE,
            rule.severity,
            FORMAT_IN_TEXT_DSL_MSG,
            FORMAT_IN_TEXT_DSL_NOTE,
            out,
        );
    }
}

fn check_format_in_plain_call(
    rule: &ResolvedRule<FormatInTextDslDefaults>,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let callee_ok = node
        .child_by_field_name("function")
        .and_then(|func| compact_text(func, source))
        .is_some_and(|callee| {
            rule.options
                .plain_fns
                .iter()
                .any(|target| matches_qualified_suffix(&callee, target))
        });
    let has_format_arg = callee_ok
        && node
            .child_by_field_name("arguments")
            .filter(|args| args.kind() == "arguments")
            .is_some_and(|args| {
                let mut cursor = args.walk();
                args.named_children(&mut cursor)
                    .any(|arg| is_std_format_macro(arg, source))
            });
    if has_format_arg {
        emit_diag(
            path,
            node,
            NO_FORMAT_IN_TEXT_DSL_RULE,
            rule.severity,
            FORMAT_IN_TEXT_DSL_MSG,
            FORMAT_IN_TEXT_DSL_NOTE,
            out,
        );
    }
}

fn check_no_imperative_text_builder(
    rule: &ResolvedRule<ImperativeTextBuilderDefaults>,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let mut cursor = node.walk();
    let is_mut = node
        .children(&mut cursor)
        .any(|child| child.kind() == "mutable_specifier");
    let matches_builder = is_mut
        && node
            .child_by_field_name("value")
            .and_then(root_constructor_call)
            .is_some_and(|call| is_zero_arg_builder_call(call, source, &rule.options.constructors));
    if matches_builder {
        emit_diag(
            path,
            node,
            NO_IMPERATIVE_TEXT_BUILDER_RULE,
            rule.severity,
            IMPERATIVE_TEXT_BUILDER_MSG,
            IMPERATIVE_TEXT_BUILDER_NOTE,
            out,
        );
    }
}

fn root_constructor_call(mut expr: Node<'_>) -> Option<Node<'_>> {
    loop {
        match expr.kind() {
            "call_expression" => {
                let mut func = expr.child_by_field_name("function")?;
                if func.kind() == "generic_function" {
                    func = func.child_by_field_name("function")?;
                }
                if func.kind() == "field_expression" {
                    expr = func.child_by_field_name("value")?;
                    continue;
                }
                return Some(expr);
            }
            "try_expression" | "parenthesized_expression" => {
                let mut cursor = expr.walk();
                expr = expr
                    .named_children(&mut cursor)
                    .find(|child| !child.is_extra())?;
            }
            _ => return None,
        }
    }
}

fn is_zero_arg_builder_call(call: Node<'_>, source: &[u8], constructors: &[String]) -> bool {
    let callee_matches = call
        .child_by_field_name("function")
        .and_then(|func| compact_text(func, source))
        .is_some_and(|callee| {
            constructors
                .iter()
                .any(|ctor| matches_qualified_suffix(&callee, ctor))
        });
    let zero_args = call
        .child_by_field_name("arguments")
        .filter(|args| args.kind() == "arguments")
        .is_some_and(|args| {
            let mut cursor = args.walk();
            args.named_children(&mut cursor)
                .all(|child| child.is_extra())
        });
    callee_matches && zero_args
}

fn token_tree_contains_format_bang(root: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.kind() == "identifier"
            && cur.utf8_text(source).ok() == Some("format")
            && cur
                .next_sibling()
                .and_then(|sib| sib.utf8_text(source).ok())
                == Some("!")
            && has_std_format_qualifier(cur, source)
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

fn has_std_format_qualifier(ident: Node<'_>, source: &[u8]) -> bool {
    let Some(sep) = ident
        .prev_sibling()
        .filter(|prev| prev.utf8_text(source).ok() == Some("::"))
    else {
        return true;
    };
    sep.prev_sibling()
        .filter(|root| matches!(root.utf8_text(source).ok(), Some("std" | "alloc")))
        .is_some_and(|root| {
            root.prev_sibling()
                .filter(|prev| prev.utf8_text(source).ok() == Some("::"))
                .and_then(|prev| prev.prev_sibling())
                .is_none_or(|prev| {
                    !matches!(
                        prev.kind(),
                        "identifier" | "crate" | "self" | "super" | "metavariable"
                    )
                })
        })
}

fn is_std_format_macro(arg: Node<'_>, source: &[u8]) -> bool {
    arg.kind() == "macro_invocation"
        && arg
            .child_by_field_name("macro")
            .and_then(|mac| compact_text(mac, source))
            .is_some_and(|name| {
                matches!(
                    name.as_str(),
                    "format"
                        | "std::format"
                        | "alloc::format"
                        | "::std::format"
                        | "::alloc::format"
                )
            })
}

fn matches_qualified_suffix(raw: &str, suffix: &str) -> bool {
    let raw_trimmed = raw.trim();
    let candidate = raw_trimmed.strip_prefix("::").unwrap_or(raw_trimmed);
    let suffix_trimmed = suffix.trim();
    let target = suffix_trimmed.strip_prefix("::").unwrap_or(suffix_trimmed);
    let prefix = (!candidate.is_empty() && !target.is_empty())
        .then(|| candidate.strip_suffix(target))
        .flatten();
    match prefix {
        None => false,
        Some("") => true,
        Some(rest) => rest.strip_suffix("::").is_some_and(|head| {
            !head.is_empty()
                && head.split("::").all(|seg| {
                    !seg.is_empty()
                        && seg
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                })
        }),
    }
}
