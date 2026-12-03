//! Built-in `@std/luau` rules for parsed Luau syntax trees.

use tree_sitter::Node;

use super::rule_enabled;
use crate::diagnostic::{Diagnostic, Span};
use crate::plan::{Plan, Severity};

#[derive(Debug)]
pub(super) struct LuauRules {
    no_parent_require: bool,
}

impl LuauRules {
    pub(super) fn from_plan(plan: &Plan) -> Self {
        Self {
            no_parent_require: rule_enabled(&plan.disabled, "luau/no-parent-require"),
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
        if !text.starts_with("require") {
            return;
        }
        let Some(after) = text.strip_prefix("require").map(str::trim_start) else {
            return;
        };
        if !(after.starts_with('(') || after.starts_with('"') || after.starts_with('\'')) {
            return;
        }
        if after.contains("..") {
            out.push(Diagnostic {
                rule_id: "luau/no-parent-require".to_owned(),
                path: path.to_owned(),
                span: Span::from_node(node),
                severity: Severity::Error,
                message: "parent-directory require('..') is forbidden; use a .luaurc @alias"
                    .to_owned(),
                note: Some("Declare an alias in .luaurc and require('@alias/...').".to_owned()),
                fix: None,
            });
        }
    }
}
