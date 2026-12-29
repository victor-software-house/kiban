//! Native `rust/no-manual-field-projection` rule for Rust structs.

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::{
    diagnostic::Diagnostic,
    error::KibanError,
    plan::{Plan, Severity},
};
use kiban_syntax::Node;
use serde::Deserialize;

use super::hygiene::{compact_text, emit_diag, has_empty_args, resolve_rule_config};
use crate::checks::{ThresholdPair, ThresholdSpec};

pub(super) const NO_MANUAL_FIELD_PROJECTION_RULE: &str = "rust/no-manual-field-projection";

const DEFAULT_WARN_FIELDS: usize = 2;
const DEFAULT_MIN_FIELDS: usize = 3;

const COPY_CONV_METHODS: &[&str] = &["clone", "into", "to_owned"];

const EXCLUDED_GETTER_METHODS: &[&str] = &[
    "len",
    "capacity",
    "is_empty",
    "is_some",
    "is_none",
    "is_ok",
    "is_err",
    "count",
    "clone",
    "into",
    "to_owned",
    "to_string",
    "as_str",
    "as_bytes",
    "as_slice",
    "as_ref",
    "as_deref",
    "elapsed",
];

const PROJECTION_NOTE: &str = "Eliminate twin or shadow structs first (named presets, typestate, a newtype wrapper, or `bok::Partial`), or embed a shared core sub-struct (`#[serde(flatten)]`, `#[command(flatten)]`, `#[bok(nested)]`).";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectionOptions {
    min_fields: Option<usize>,
    warn_fields: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct ProjectionConfig {
    thresholds: ThresholdPair,
    severity_override: Option<Severity>,
}

/// Compiled Rust field copy rule.
#[derive(Debug)]
pub(super) struct ProjectionRules {
    no_manual_field_projection: Option<ProjectionConfig>,
}

impl ProjectionRules {
    pub(super) fn from_plan(plan: &Plan) -> Result<Self, KibanError> {
        let no_manual_field_projection = match resolve_rule_config::<ProjectionOptions>(
            plan,
            NO_MANUAL_FIELD_PROJECTION_RULE,
            Severity::Error,
        )? {
            Some(resolved) => {
                let thresholds = resolve_projection_thresholds(
                    resolved.options.warn_fields,
                    resolved.options.min_fields,
                )?;
                thresholds.is_enabled().then_some(ProjectionConfig {
                    thresholds,
                    severity_override: resolved.severity_override,
                })
            }
            None => None,
        };

        Ok(Self {
            no_manual_field_projection,
        })
    }

    pub(super) const fn disabled() -> Self {
        Self {
            no_manual_field_projection: None,
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.no_manual_field_projection.is_some()
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        let Some(cfg) = self.no_manual_field_projection else {
            return;
        };
        match node.kind() {
            "struct_expression" => check_struct_expr_projection(cfg, path, node, source, out),
            "function_item" => check_fn_destructure_projection(cfg, path, node, source, out),
            _ => {}
        }
    }
}

fn resolve_projection_thresholds(
    warn: Option<usize>,
    fail: Option<usize>,
) -> Result<ThresholdPair, KibanError> {
    let spec = ThresholdSpec {
        rule: NO_MANUAL_FIELD_PROJECTION_RULE,
        warn_key: "warn_fields",
        fail_key: "min_fields",
        warn,
        fail,
        default_warn: DEFAULT_WARN_FIELDS,
        default_fail: DEFAULT_MIN_FIELDS,
        upper_bound: None,
    };
    ThresholdPair::resolve(spec)
}

fn check_struct_expr_projection(
    cfg: ProjectionConfig,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some(list) = field_initializer_list(node) else {
        return;
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut cursor = list.walk();
    for init in list.named_children(&mut cursor) {
        if init.kind() == "field_initializer"
            && let Some(src) = projected_source(init, source)
        {
            *counts.entry(src).or_insert(0) += 1;
        }
    }
    let max_count = counts.into_values().max().unwrap_or(0);
    emit_projection_diag(cfg, path, node, max_count, out);
}

fn projected_source(init: Node<'_>, source: &[u8]) -> Option<String> {
    let field_name = init
        .child_by_field_name("field")
        .and_then(|f| f.utf8_text(source).ok())
        .map(str::trim)?;
    let value = init.child_by_field_name("value")?;

    direct_field_source(value, source)
        .or_else(|| same_named_getter_source(value, field_name, source))
}

fn direct_field_source(value: Node<'_>, source: &[u8]) -> Option<String> {
    let field_expr = if value.kind() == "field_expression" {
        value
    } else {
        unwrap_copy_conv_call(value, source).filter(|inner| inner.kind() == "field_expression")?
    };
    field_expr
        .child_by_field_name("value")
        .and_then(|recv| compact_text(recv, source))
}

fn same_named_getter_source(value: Node<'_>, field_name: &str, source: &[u8]) -> Option<String> {
    let getter_call = unwrap_copy_conv_call(value, source).unwrap_or(value);
    if getter_call.kind() != "call_expression" || !has_empty_args(getter_call, source) {
        return None;
    }
    let func = getter_call
        .child_by_field_name("function")
        .filter(|f| f.kind() == "field_expression")?;
    let method = func
        .child_by_field_name("field")
        .and_then(|f| f.utf8_text(source).ok())
        .map(str::trim)?;
    (method == field_name && !EXCLUDED_GETTER_METHODS.contains(&method))
        .then(|| {
            func.child_by_field_name("value")
                .and_then(|recv| compact_text(recv, source))
        })
        .flatten()
}

fn unwrap_copy_conv_call<'a>(node: Node<'a>, source: &[u8]) -> Option<Node<'a>> {
    if node.kind() != "call_expression" || !has_empty_args(node, source) {
        return None;
    }
    let func = node
        .child_by_field_name("function")
        .filter(|f| f.kind() == "field_expression")?;
    let method = func
        .child_by_field_name("field")
        .and_then(|f| f.utf8_text(source).ok())
        .map(str::trim)?;
    COPY_CONV_METHODS
        .contains(&method)
        .then(|| func.child_by_field_name("value"))
        .flatten()
}

fn check_fn_destructure_projection(
    cfg: ProjectionConfig,
    path: &str,
    fn_node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let mut patterns: Vec<BTreeSet<&str>> = Vec::new();
    let mut exprs: Vec<BTreeSet<&str>> = Vec::new();
    collect_fn_projection_parts(fn_node, source, &mut patterns, &mut exprs);

    let max_overlap = patterns
        .iter()
        .flat_map(|pat| exprs.iter().map(|expr| pat.intersection(expr).count()))
        .max()
        .unwrap_or(0);
    emit_projection_diag(cfg, path, fn_node, max_overlap, out);
}

fn collect_fn_projection_parts<'a>(
    root: Node<'a>,
    source: &'a [u8],
    patterns: &mut Vec<BTreeSet<&'a str>>,
    exprs: &mut Vec<BTreeSet<&'a str>>,
) {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.id() != root.id() && cur.kind() == "function_item" {
            continue;
        }
        match cur.kind() {
            "struct_pattern" => {
                let vars = extract_struct_pattern_vars(cur, source);
                if !vars.is_empty() {
                    patterns.push(vars);
                }
            }
            "struct_expression" => {
                let vars = extract_struct_expr_vars(cur, source);
                if !vars.is_empty() {
                    exprs.push(vars);
                }
            }
            _ => {}
        }
        let mut cursor = cur.walk();
        for child in cur.named_children(&mut cursor) {
            stack.push(child);
        }
    }
}

fn extract_struct_pattern_vars<'a>(pat: Node<'_>, source: &'a [u8]) -> BTreeSet<&'a str> {
    let mut vars = BTreeSet::new();
    let mut cursor = pat.walk();
    for field_pat in pat.named_children(&mut cursor) {
        if field_pat.kind() != "field_pattern" {
            continue;
        }
        if let Some(bound) = field_pat.child_by_field_name("pattern") {
            if bound.kind() == "identifier"
                && let Ok(name) = bound.utf8_text(source)
            {
                vars.insert(name.trim());
            }
        } else {
            let mut fc = field_pat.walk();
            if let Some(name) = field_pat
                .named_children(&mut fc)
                .find(|c| c.kind() == "shorthand_field_identifier")
                .and_then(|c| c.utf8_text(source).ok())
            {
                vars.insert(name.trim());
            }
        }
    }
    vars
}

fn extract_struct_expr_vars<'a>(expr: Node<'_>, source: &'a [u8]) -> BTreeSet<&'a str> {
    let mut vars = BTreeSet::new();
    let Some(list) = field_initializer_list(expr) else {
        return vars;
    };
    let mut cursor = list.walk();
    for init in list.named_children(&mut cursor) {
        match init.kind() {
            "shorthand_field_initializer" => {
                if let Ok(name) = init.utf8_text(source) {
                    vars.insert(name.trim());
                }
            }
            "field_initializer" => {
                if let Some(value) = init.child_by_field_name("value") {
                    let ident_node = if value.kind() == "identifier" {
                        Some(value)
                    } else {
                        unwrap_copy_conv_call(value, source)
                            .filter(|inner| inner.kind() == "identifier")
                    };
                    if let Some(name) = ident_node.and_then(|n| n.utf8_text(source).ok()) {
                        vars.insert(name.trim());
                    }
                }
            }
            _ => {}
        }
    }
    vars
}

fn field_initializer_list(struct_expr: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = struct_expr.walk();
    struct_expr
        .named_children(&mut cursor)
        .find(|child| child.kind() == "field_initializer_list")
}

fn emit_projection_diag(
    cfg: ProjectionConfig,
    path: &str,
    node: Node<'_>,
    projected_count: usize,
    out: &mut Vec<Diagnostic>,
) {
    if let Some(fail_limit) = cfg.thresholds.fail
        && projected_count >= fail_limit.get()
    {
        let severity = cfg.severity_override.unwrap_or(Severity::Error);
        emit_diag(
            path,
            node,
            NO_MANUAL_FIELD_PROJECTION_RULE,
            severity,
            format!(
                "struct manually projects {projected_count} fields from one source (limit {fail_limit}) instead of composing a shared type"
            ),
            PROJECTION_NOTE,
            out,
        );
    } else if let Some(warn_limit) = cfg.thresholds.warn
        && projected_count >= warn_limit.get()
    {
        let severity = cfg.severity_override.unwrap_or(Severity::Warn);
        emit_diag(
            path,
            node,
            NO_MANUAL_FIELD_PROJECTION_RULE,
            severity,
            format!(
                "struct manually projects {projected_count} fields from one source (warns at {warn_limit}); consider composing a shared type"
            ),
            PROJECTION_NOTE,
            out,
        );
    }
}
