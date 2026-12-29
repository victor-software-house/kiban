//! Rule run context and typed rule findings.
//!
//! Rule checks return typed [`RuleFinding`] values. [`RuleContext`] turns each
//! finding into a [`Diagnostic`] once.

use ctl_core::document::Text;
use kiban_core::{
    diagnostic::{Diagnostic, RichText},
    plan::Severity,
};
use kiban_syntax::{Node, node_span};

/// Finding returned by a native rule check.
///
/// Each finding defines its rule ID, message, and optional note with
/// `ctl_core::document::text!`. Checks stay pure and do not build diagnostics
/// by hand.
pub trait RuleFinding {
    /// Stable rule ID (for example `"rust/no-duplicate-serde-bok"`).
    fn rule_id(&self) -> &'static str;

    /// Primary message with inline roles.
    fn message(&self) -> Text;

    /// Optional help note with inline roles.
    fn note(&self) -> Option<Text> {
        None
    }
}

/// Per-file context that stores the path, source bytes, and diagnostic list.
#[derive(Debug)]
pub struct RuleContext<'a> {
    path: &'a str,
    source: &'a [u8],
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl<'a> RuleContext<'a> {
    /// Create a rule execution context over one file and diagnostic sink.
    #[must_use]
    pub const fn new(
        path: &'a str,
        source: &'a [u8],
        diagnostics: &'a mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            path,
            source,
            diagnostics,
        }
    }

    /// Raw UTF-8 source bytes of the file being checked.
    #[must_use]
    pub const fn source(&self) -> &'a [u8] {
        self.source
    }

    /// Emit `finding` anchored on `node` at `severity`.
    pub fn report(&mut self, node: Node<'_>, severity: Severity, finding: &impl RuleFinding) {
        let rich_message = RichText::new(finding.message());
        let rich_note = finding.note().map(RichText::new);
        let note_plain = rich_note.as_ref().map(RichText::plain_text);
        self.diagnostics.push(
            Diagnostic::builder()
                .rule_id(finding.rule_id())
                .path(self.path)
                .span(node_span(node))
                .severity(severity)
                .message(rich_message.plain_text())
                .maybe_note(note_plain)
                .rich_message(rich_message)
                .maybe_rich_note(rich_note)
                .build(),
        );
    }

    /// Emit `finding` when `Some`, ignoring `None`.
    pub fn report_if(
        &mut self,
        node: Node<'_>,
        severity: Severity,
        finding: Option<impl RuleFinding>,
    ) {
        if let Some(finding) = finding {
            self.report(node, severity, &finding);
        }
    }
}
