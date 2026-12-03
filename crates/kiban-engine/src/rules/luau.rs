//! Built-in `@std/luau` rules for parsed Luau syntax trees.

use kiban_core::diagnostic::Diagnostic;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::{Node, node_span};

use super::{pack_enabled, rule_enabled};

const LUAU_PACKS: &[&str] = &["@std/luau", "luau"];

#[derive(Debug)]
pub(super) struct LuauRules {
    no_parent_require: bool,
}

impl LuauRules {
    pub(super) fn from_plan(plan: &Plan) -> Self {
        let pack_on = pack_enabled(&plan.packs, LUAU_PACKS);
        Self {
            no_parent_require: pack_on && rule_enabled(&plan.disabled, "luau/no-parent-require"),
        }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.no_parent_require
    }

    pub(super) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        if !self.no_parent_require || node.kind() != "function_call" {
            return;
        }
        let Ok(text) = node.utf8_text(source) else {
            return;
        };
        let Some(after) = text.strip_prefix("require").map(str::trim_start) else {
            return;
        };
        let Some(specifier) = extract_require_specifier(after) else {
            return;
        };
        if specifier.split(['/', '\\']).any(|segment| segment == "..") {
            out.push(Diagnostic {
                rule_id: "luau/no-parent-require".to_owned(),
                path: path.to_owned(),
                span: node_span(node),
                severity: Severity::Error,
                message: "parent-directory require('..') is forbidden; use a .luaurc @alias"
                    .to_owned(),
                note: Some("Declare an alias in .luaurc and require('@alias/...').".to_owned()),
                fix: None,
            });
        }
    }
}

fn extract_require_specifier(after_require: &str) -> Option<&str> {
    let arg = after_require
        .strip_prefix('(')
        .map_or(after_require, str::trim_start);
    if let Some(rest) = arg.strip_prefix('"') {
        rest.split('"').next()
    } else if let Some(rest) = arg.strip_prefix('\'') {
        rest.split('\'').next()
    } else {
        None
    }
}
