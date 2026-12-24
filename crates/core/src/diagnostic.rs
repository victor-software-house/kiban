//! Diagnostic spans, text edits, and output formatters.

use std::io::{self, Error, Write};

use bon::Builder;
use serde::{Deserialize, Serialize};

use crate::error::KibanError;
use crate::plan::Severity;

/// One 1-indexed source range with exact UTF-8 byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Span {
    /// 1-indexed start line.
    pub line: usize,
    /// 1-indexed start column in bytes.
    pub column: usize,
    /// 1-indexed end line.
    pub end_line: usize,
    /// 1-indexed end column in bytes.
    pub end_column: usize,
    /// Start byte offset in the file.
    pub byte_start: usize,
    /// Exclusive end byte offset in the file.
    pub byte_end: usize,
}

/// Byte-range replacement for `--fix` and editor quick-fixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    /// Start byte offset in the file.
    pub byte_start: usize,
    /// Exclusive end byte offset in the file.
    pub byte_end: usize,
    /// Replacement UTF-8 text.
    pub replacement: String,
}

/// Secondary source location linked from a [`Diagnostic`] (for example a
/// cross-file clone peer or canonical helper site).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedLocation {
    /// Repository-relative POSIX file path.
    pub path: String,
    /// Source span at the related site.
    pub span: Span,
    /// Short explanation of why this location relates to the diagnostic.
    pub message: String,
}

/// One finding emitted by a rule or suppression check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Builder)]
#[builder(derive(Debug))]
pub struct Diagnostic {
    /// Unique rule identifier (for example `rust/no-escaped-quote`).
    #[builder(into)]
    pub rule_id: String,
    /// Repository-relative POSIX file path.
    #[builder(into)]
    pub path: String,
    /// Source span of the finding.
    pub span: Span,
    /// Diagnostic severity (`error` or `warn`).
    pub severity: Severity,
    /// Short finding message.
    #[builder(into)]
    pub message: String,
    /// Optional fix guidance.
    #[builder(into)]
    pub note: Option<String>,
    /// Optional automated replacement edit.
    pub fix: Option<TextEdit>,
    /// Optional peer or canonical locations surfaced in editors via LSP
    /// `DiagnosticRelatedInformation`.
    #[builder(default)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedLocation>,
}

/// Sorts diagnostics stably by path, start line, start column, and rule ID.
pub fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.span.line.cmp(&b.span.line))
            .then_with(|| a.span.column.cmp(&b.span.column))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
}

/// Output format for `kiban check`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputFormat {
    /// Plain `path:line:col: severity [rule]: message` lines.
    #[default]
    Terminal,
    /// GitHub Actions workflow annotation commands.
    Github,
    /// Pretty-printed JSON report.
    Json,
}

impl OutputFormat {
    /// Accepted Luau string literals for `OutputFormat`.
    pub const LUAU_LITERALS: &[&str] = &["terminal", "github", "json"];

    /// Parses a format flag (`terminal`, `github`, or `json`).
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::Plan`] when the format name is unknown.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "terminal" => Ok(Self::Terminal),
            "github" => Ok(Self::Github),
            "json" => Ok(Self::Json),
            other => Err(KibanError::Plan(format!(
                r#"unknown format {other:?}; expected "terminal", "github", or "json""#
            ))),
        }
    }
}

/// Writes diagnostics in terminal, GitHub Actions, or JSON format.
///
/// # Errors
///
/// Fails with `io::Error` if writing to `out` fails.
pub fn write_diagnostics(
    diagnostics: &[Diagnostic],
    format: OutputFormat,
    out: &mut impl Write,
) -> io::Result<()> {
    match format {
        OutputFormat::Terminal => {
            for diag in diagnostics {
                let level = match diag.severity {
                    Severity::Error => "error",
                    Severity::Warn => "warning",
                    Severity::Off => continue,
                };
                writeln!(
                    out,
                    "{}:{}:{}: {level} [{}]: {}",
                    diag.path, diag.span.line, diag.span.column, diag.rule_id, diag.message
                )?;
            }
            Ok(())
        }
        OutputFormat::Github => {
            for diag in diagnostics {
                let level = match diag.severity {
                    Severity::Error => "error",
                    Severity::Warn => "warning",
                    Severity::Off => continue,
                };
                writeln!(
                    out,
                    "::{level} file={},line={},col={},endLine={},endColumn={},title={}::{}",
                    escape_github_prop(&diag.path),
                    diag.span.line,
                    diag.span.column,
                    diag.span.end_line,
                    diag.span.end_column,
                    escape_github_prop(&diag.rule_id),
                    escape_github_message(&diag.message)
                )?;
            }
            Ok(())
        }
        OutputFormat::Json => {
            let rendered = serde_json::to_string_pretty(diagnostics)
                .map_err(|err| Error::other(err.to_string()))?;
            writeln!(out, "{rendered}")
        }
    }
}

fn escape_github_message(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_prop(text: &str) -> String {
    escape_github_message(text)
        .replace(':', "%3A")
        .replace(',', "%2C")
}
