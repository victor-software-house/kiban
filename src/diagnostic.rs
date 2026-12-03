//! Diagnostic spans, text edits, and output formatters.

use std::io::{self, Write};

use serde::{Deserialize, Serialize};
use tree_sitter::Node;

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

impl Span {
    /// Builds a 1-indexed span from a Tree-sitter node.
    #[must_use]
    pub fn from_node(node: Node<'_>) -> Self {
        let start = node.start_position();
        let end = node.end_position();
        Self {
            line: start.row + 1,
            column: start.column + 1,
            end_line: end.row + 1,
            end_column: end.column + 1,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
        }
    }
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

/// One finding emitted by a rule or suppression check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Unique rule identifier (for example `rust/no-escaped-quote`).
    pub rule_id: String,
    /// Repository-relative POSIX file path.
    pub path: String,
    /// Source span of the finding.
    pub span: Span,
    /// Diagnostic severity (`error` or `warn`).
    pub severity: Severity,
    /// Short finding message.
    pub message: String,
    /// Optional fix guidance.
    pub note: Option<String>,
    /// Optional automated replacement edit.
    pub fix: Option<TextEdit>,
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

/// Writes diagnostics in terminal or GitHub Actions format.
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
                .map_err(|err| io::Error::other(err.to_string()))?;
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
