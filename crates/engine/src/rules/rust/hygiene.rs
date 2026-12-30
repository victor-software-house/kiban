//! Native `@std/rust` path, import, and call rules.

mod imports;
mod text_dsl;
mod wrappers;

use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{Plan, Severity},
};
use kiban_syntax::{Node, node_span};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use self::{
    imports::{
        NO_REPEATED_USE_PREFIX_RULE, check_no_repeated_use_decl, check_no_repeated_use_list,
    },
    text_dsl::TextDslRules,
    wrappers::{
        NO_PASSTHROUGH_WRAPPER_RULE, NO_STRINGLY_ERROR_FORMAT_RULE, check_no_passthrough_wrapper,
        check_no_stringly_error_format,
    },
};
use crate::checks::{is_disabled, lookup_override};

pub(super) const MAX_PATH_SEGMENTS_RULE: &str = "rust/max-path-segments";
pub(super) const NO_SUPER_SUPER_RULE: &str = "rust/no-super-super";

const DEFAULT_MAX_PATH_SEGMENTS: usize = 2;

/// Resolved rule state after `disable`, `severity`, and `allow` checks.
#[derive(Debug, Clone, Copy)]
pub(super) struct ResolvedRule<T> {
    pub(super) severity: Severity,
    pub(super) severity_override: Option<Severity>,
    pub(super) options: T,
}

/// Empty options for rules that take only `severity` and `allow`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EmptyOptions {}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaxPathSegmentsOptions {
    max_segments: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct MaxPathSegmentsConfig {
    max_segments: usize,
    severity: Severity,
}

/// Compiled Rust path, import, and call rules.
#[derive(Debug)]
pub(super) struct HygieneRules {
    max_path_segments: Option<MaxPathSegmentsConfig>,
    no_super_super: Option<Severity>,
    no_repeated_use_prefix: Option<Severity>,
    no_stringly_error_format: Option<Severity>,
    no_passthrough_wrapper: Option<Severity>,
    text_dsl: TextDslRules,
}

impl HygieneRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let max_path_segments = match resolve_rule_config::<MaxPathSegmentsOptions>(
            plan,
            MAX_PATH_SEGMENTS_RULE,
            Severity::Error,
        )? {
            Some(resolved) => {
                let max_segments = resolved
                    .options
                    .max_segments
                    .unwrap_or(DEFAULT_MAX_PATH_SEGMENTS);
                if max_segments == 0 {
                    return Err(KibanError::out_of_range(
                        format!("{MAX_PATH_SEGMENTS_RULE}.max_segments"),
                        max_segments,
                        "must be at least 1",
                    ));
                }
                Some(MaxPathSegmentsConfig {
                    max_segments,
                    severity: resolved.severity,
                })
            }
            None => None,
        };

        let no_super_super =
            resolve_rule_config::<EmptyOptions>(plan, NO_SUPER_SUPER_RULE, Severity::Error)?
                .map(|r| r.severity);
        let no_repeated_use_prefix = resolve_rule_config::<EmptyOptions>(
            plan,
            NO_REPEATED_USE_PREFIX_RULE,
            Severity::Error,
        )?
        .map(|r| r.severity);
        let no_stringly_error_format = resolve_rule_config::<EmptyOptions>(
            plan,
            NO_STRINGLY_ERROR_FORMAT_RULE,
            Severity::Error,
        )?
        .map(|r| r.severity);
        let no_passthrough_wrapper = resolve_rule_config::<EmptyOptions>(
            plan,
            NO_PASSTHROUGH_WRAPPER_RULE,
            Severity::Error,
        )?
        .map(|r| r.severity);

        let text_dsl = TextDslRules::from_plan(plan)?;

        Ok(Self {
            max_path_segments,
            no_super_super,
            no_repeated_use_prefix,
            no_stringly_error_format,
            no_passthrough_wrapper,
            text_dsl,
        })
    }

    pub(super) const fn disabled() -> Self {
        Self {
            max_path_segments: None,
            no_super_super: None,
            no_repeated_use_prefix: None,
            no_stringly_error_format: None,
            no_passthrough_wrapper: None,
            text_dsl: TextDslRules::disabled(),
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.max_path_segments.is_some()
            || self.no_super_super.is_some()
            || self.no_repeated_use_prefix.is_some()
            || self.no_stringly_error_format.is_some()
            || self.no_passthrough_wrapper.is_some()
            || self.text_dsl.is_active()
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        self.text_dsl.check_node(path, node, source, out);
        match node.kind() {
            "scoped_identifier" | "scoped_type_identifier" => {
                if let Some(cfg) = self.max_path_segments {
                    check_max_path_segments(cfg, path, node, source, out);
                }
                if let Some(severity) = self.no_super_super {
                    check_no_super_super(severity, path, node, source, out);
                }
            }
            "scoped_use_list" => {
                if let Some(severity) = self.no_super_super {
                    check_no_super_super(severity, path, node, source, out);
                }
            }
            "use_declaration" => {
                if let Some(severity) = self.no_repeated_use_prefix {
                    check_no_repeated_use_decl(severity, path, node, source, out);
                }
            }
            "use_list" => {
                if let Some(severity) = self.no_repeated_use_prefix {
                    check_no_repeated_use_list(severity, path, node, source, out);
                }
            }
            "call_expression" => {
                if let Some(severity) = self.no_stringly_error_format {
                    check_no_stringly_error_format(severity, path, node, source, out);
                }
            }
            "function_item" => {
                if let Some(severity) = self.no_passthrough_wrapper {
                    check_no_passthrough_wrapper(severity, path, node, source, out);
                }
            }
            _ => {}
        }
    }
}

/// Reads a rule override from `plan`, checks `severity` and `allow`, and parses
/// `T`.
pub(super) fn resolve_rule_config<T: DeserializeOwned + Default>(
    plan: &Plan,
    rule_id: &str,
    default_severity: Severity,
) -> Result<Option<ResolvedRule<T>>, KibanError> {
    if is_disabled(plan, rule_id) {
        return Ok(None);
    }
    match lookup_override(plan, rule_id) {
        None => Ok(Some(ResolvedRule {
            severity: default_severity,
            severity_override: None,
            options: T::default(),
        })),
        Some(Value::Object(map)) => resolve_override_object(map, rule_id, default_severity),
        Some(other) => {
            let options: T = serde_json::from_value(other.clone())
                .map_err(|err| KibanError::parse(format!("configuration for {rule_id}"), err))?;
            Ok(Some(ResolvedRule {
                severity: default_severity,
                severity_override: None,
                options,
            }))
        }
    }
}

fn resolve_override_object<T: DeserializeOwned>(
    map: &Map<String, Value>,
    rule_id: &str,
    default_severity: Severity,
) -> Result<Option<ResolvedRule<T>>, KibanError> {
    let mut filtered = map.clone();
    let severity_override = match filtered.remove("severity") {
        Some(val) => {
            let text = val.as_str().ok_or_else(|| {
                KibanError::invalid_setting(
                    format!("{rule_id}.severity"),
                    val.to_string(),
                    r#""error", "warn", or "off""#,
                )
            })?;
            let parsed = Severity::parse(text)?;
            if parsed == Severity::Off {
                return Ok(None);
            }
            Some(parsed)
        }
        None => None,
    };

    if let Some(allow_val) = filtered.remove("allow") {
        let _validated: Vec<String> = serde_json::from_value(allow_val)
            .map_err(|err| KibanError::parse(format!("configuration for {rule_id}"), err))?;
    }

    let options: T = serde_json::from_value(Value::Object(filtered))
        .map_err(|err| KibanError::parse(format!("configuration for {rule_id}"), err))?;
    Ok(Some(ResolvedRule {
        severity: severity_override.unwrap_or(default_severity),
        severity_override,
        options,
    }))
}

pub(super) fn emit_diag(
    path: &str,
    node: Node<'_>,
    rule_id: &str,
    severity: Severity,
    message: impl Into<String>,
    help: &str,
    out: &mut Vec<Diagnostic>,
) {
    out.push(
        Diagnostic::builder()
            .rule_id(rule_id)
            .path(path)
            .span(node_span(node))
            .severity(severity)
            .message(message)
            .note(help)
            .build(),
    );
}

pub(super) fn first_code_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| !matches!(child.kind(), "line_comment" | "block_comment"))
}

pub(super) fn single_code_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    let mut found = None;
    for child in node.named_children(&mut cursor) {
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

pub(super) fn has_empty_args(call: Node<'_>, source: &[u8]) -> bool {
    call.child_by_field_name("arguments")
        .and_then(|args| args.utf8_text(source).ok())
        .is_some_and(|raw| {
            raw.strip_prefix('(')
                .and_then(|inner| inner.strip_suffix(')'))
                .is_some_and(|inner| inner.trim().is_empty())
        })
}

pub(super) fn compact_text(node: Node<'_>, source: &[u8]) -> Option<String> {
    let raw = node.utf8_text(source).ok()?;
    let compact: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    (!compact.is_empty()).then_some(compact)
}

pub(super) fn is_inside_ancestor(node: Node<'_>, predicate: impl Fn(Node<'_>) -> bool) -> bool {
    let mut cur = node.parent();
    while let Some(ancestor) = cur {
        if predicate(ancestor) {
            return true;
        }
        cur = ancestor.parent();
    }
    false
}

fn check_max_path_segments(
    cfg: MaxPathSegmentsConfig,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let segments = path_segment_count(node);
    let skipped = segments <= cfg.max_segments
        || is_nested_path_prefix(node)
        || is_inside_ancestor(node, |ancestor| {
            matches!(
                ancestor.kind(),
                "use_declaration"
                    | "attribute_item"
                    | "inner_attribute_item"
                    | "visibility_modifier"
            )
        })
        || node
            .utf8_text(source)
            .is_ok_and(|text| starts_with_self_or_type_param(text.trim()));
    if !skipped {
        emit_diag(
            path,
            node,
            MAX_PATH_SEGMENTS_RULE,
            cfg.severity,
            format!(
                "path has {segments} segments (max {}); import or alias the parent module or type with `use`",
                cfg.max_segments
            ),
            "Keep qualified references outside `use` declarations within the segment limit; import deeper types or enums at the top of the module.",
            out,
        );
    }
}

fn path_segment_count(node: Node<'_>) -> usize {
    match node.kind() {
        "scoped_identifier" | "scoped_type_identifier" => {
            node.child_by_field_name("path")
                .map_or(0, path_segment_count)
                + 1
        }
        "generic_type" => node
            .child_by_field_name("type")
            .map_or(1, path_segment_count),
        _ => 1,
    }
}

fn starts_with_self_or_type_param(text: &str) -> bool {
    if text.starts_with("Self::") {
        return true;
    }
    let mut chars = text.chars();
    chars.next().is_some_and(|ch| ch.is_ascii_uppercase()) && chars.as_str().starts_with("::")
}

fn is_nested_path_prefix(node: Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let direct_path = matches!(
        parent.kind(),
        "scoped_identifier" | "scoped_type_identifier"
    ) && parent
        .child_by_field_name("path")
        .is_some_and(|p| p.id() == node.id());
    let generic_path = parent.kind() == "generic_type"
        && parent
            .child_by_field_name("type")
            .is_some_and(|t| t.id() == node.id())
        && parent.parent().is_some_and(|grand| {
            matches!(grand.kind(), "scoped_identifier" | "scoped_type_identifier")
                && grand
                    .child_by_field_name("path")
                    .is_some_and(|p| p.id() == parent.id())
        });
    direct_path || generic_path
}

fn check_no_super_super(
    severity: Severity,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let path_climb = node.utf8_text(source).is_ok_and(has_super_super)
        && !is_inside_ancestor(node, |ancestor| {
            matches!(
                ancestor.kind(),
                "scoped_identifier" | "scoped_type_identifier" | "scoped_use_list"
            ) && ancestor.utf8_text(source).is_ok_and(has_super_super)
        });
    let list_climb = node.kind() == "scoped_use_list"
        && node
            .child_by_field_name("path")
            .is_some_and(|p| p.kind() == "super")
        && node
            .child_by_field_name("list")
            .filter(|list| list.kind() == "use_list")
            .is_some_and(|list| has_descendant_super(list, source));

    if path_climb || list_climb {
        emit_diag(
            path,
            node,
            NO_SUPER_SUPER_RULE,
            severity,
            "avoid `super::super::` relative climbs; import from `crate::` instead",
            "Use single-hop `super::` for an immediate parent or sibling, or import ancestor items directly via `crate::`.",
            out,
        );
    }
}

fn has_super_super(text: &str) -> bool {
    let mut prev_super = false;
    for seg in text.split("::") {
        let is_super = seg.trim() == "super";
        if prev_super && is_super {
            return true;
        }
        prev_super = is_super;
    }
    false
}

fn has_descendant_super(root: Node<'_>, source: &[u8]) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        let is_super = cur.kind() == "super"
            || (matches!(
                cur.kind(),
                "scoped_identifier" | "scoped_use_list" | "use_as_clause"
            ) && cur.utf8_text(source).is_ok_and(|text| {
                let trimmed = text.trim();
                trimmed == "super" || trimmed.starts_with("super::")
            }));
        if is_super {
            return true;
        }
        let mut cursor = cur.walk();
        for child in cur.children(&mut cursor) {
            stack.push(child);
        }
    }
    false
}
