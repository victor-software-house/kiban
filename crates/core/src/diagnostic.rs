//! Diagnostic spans, text edits, and output formatters.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    io::{self, Error, Write},
};

use bok::Builder;
use serde::{Deserialize, Serialize};

use crate::{VERSION, error::KibanError, plan::Severity};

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
    /// Optional peer or canonical locations surfaced in editors via LSP
    /// `DiagnosticRelatedInformation`.
    #[bok(default)]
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
    /// Static Analysis Results Interchange Format (SARIF) 2.1.0 JSON.
    Sarif,
}

impl OutputFormat {
    /// Accepted Luau string literals for `OutputFormat`.
    pub const LUAU_LITERALS: &[&str] = &["terminal", "github", "json", "sarif"];

    /// Parses a format flag (`terminal`, `github`, `json`, or `sarif`).
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::InvalidSetting`] when the format name is
    /// unknown.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        match raw {
            "terminal" => Ok(Self::Terminal),
            "github" => Ok(Self::Github),
            "json" => Ok(Self::Json),
            "sarif" => Ok(Self::Sarif),
            other => Err(KibanError::invalid_setting(
                "format",
                other,
                r#""terminal", "github", "json", or "sarif""#,
            )),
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
        OutputFormat::Sarif => {
            let rendered =
                render_sarif(diagnostics).map_err(|err| Error::other(err.to_string()))?;
            writeln!(out, "{rendered}")
        }
    }
}

/// Renders diagnostics as Static Analysis Results Interchange Format (SARIF)
/// 2.1.0 JSON.
///
/// # Errors
///
/// Returns [`serde_json::Error`] if JSON formatting fails.
pub fn render_sarif(diagnostics: &[Diagnostic]) -> Result<String, serde_json::Error> {
    let mut rule_ids = BTreeSet::new();
    let active: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity != Severity::Off)
        .collect();
    for diag in &active {
        rule_ids.insert(diag.rule_id.as_str());
    }

    let mut out = String::with_capacity(256 + active.len() * 192);
    let _ = writeln!(out, "{{");
    let _ = writeln!(
        out,
        r#"  "$schema": "https://json.schemastore.org/sarif-2.1.0.json","#
    );
    let _ = writeln!(out, r#"  "version": "2.1.0","#);
    let _ = writeln!(out, r#"  "runs": [{{"#);
    let _ = writeln!(out, r#"    "tool": {{ "driver": {{"#);
    let _ = writeln!(out, r#"      "name": "kiban","#);
    let _ = writeln!(
        out,
        r#"      "version": {},"#,
        serde_json::to_string(VERSION)?
    );
    let _ = write!(out, r#"      "rules": ["#);
    for (idx, id) in rule_ids.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, r#"{{ "id": {} }}"#, serde_json::to_string(id)?);
    }
    let _ = writeln!(out, "]");
    let _ = writeln!(out, "    }} }},");
    let _ = writeln!(out, r#"    "results": ["#);
    for (idx, diag) in active.iter().enumerate() {
        write_sarif_result(&mut out, diag)?;
        if idx + 1 < active.len() {
            out.push(',');
        }
        out.push('\n');
    }
    let _ = writeln!(out, "    ]");
    let _ = writeln!(out, "  }}]");
    out.push('}');
    Ok(out)
}

fn write_sarif_result(out: &mut String, diag: &Diagnostic) -> Result<(), serde_json::Error> {
    let level = match diag.severity {
        Severity::Error => "error",
        Severity::Warn | Severity::Off => "warning",
    };
    let _ = write!(
        out,
        r#"      {{ "ruleId": {}, "level": "{level}", "message": {{ "text": {} }}, "locations": [{{ "physicalLocation": {{ "artifactLocation": {{ "uri": {} }}, "region": {{ "startLine": {}, "startColumn": {}, "endLine": {}, "endColumn": {} }} }} }}]"#,
        serde_json::to_string(&diag.rule_id)?,
        serde_json::to_string(&diag.message)?,
        serde_json::to_string(&diag.path)?,
        diag.span.line.max(1),
        diag.span.column.max(1),
        diag.span.end_line.max(1),
        diag.span.end_column.max(1),
    );
    if !diag.related.is_empty() {
        out.push_str(r#", "relatedLocations": ["#);
        for (idx, loc) in diag.related.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            let _ = write!(
                out,
                r#"{{ "id": {}, "message": {{ "text": {} }}, "physicalLocation": {{ "artifactLocation": {{ "uri": {} }}, "region": {{ "startLine": {}, "startColumn": {}, "endLine": {}, "endColumn": {} }} }} }}"#,
                idx + 1,
                serde_json::to_string(&loc.message)?,
                serde_json::to_string(&loc.path)?,
                loc.span.line.max(1),
                loc.span.column.max(1),
                loc.span.end_line.max(1),
                loc.span.end_column.max(1),
            );
        }
        out.push(']');
    }
    if let Some(note) = &diag.note {
        let _ = write!(
            out,
            r#", "properties": {{ "note": {} }}"#,
            serde_json::to_string(note)?
        );
    }
    out.push_str(" }");
    Ok(())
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
