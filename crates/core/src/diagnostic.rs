//! Diagnostic spans, text edits, semantic documents, and output formatters.

mod rich_text;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    io::{self, Error, Write},
};

use bok::{Builder, EnumStr};
use ctl_core::document::{Document, ListEntry, Text, doc, text};
use serde::{Deserialize, Serialize};

pub use self::rich_text::{RichText, TextRole, TextSpan};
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

impl TextEdit {
    /// Builds a replacement edit for an explicit byte range.
    #[must_use]
    pub fn new(byte_start: usize, byte_end: usize, replacement: impl Into<String>) -> Self {
        Self {
            byte_start,
            byte_end,
            replacement: replacement.into(),
        }
    }

    /// Builds a replacement edit covering the byte range of `span`.
    #[must_use]
    pub fn for_span(span: Span, replacement: impl Into<String>) -> Self {
        Self::new(span.byte_start, span.byte_end, replacement)
    }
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
    /// Optional structured semantic spans for [`Self::message`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_message: Option<RichText>,
    /// Optional structured semantic spans for [`Self::note`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_note: Option<RichText>,
}

impl Diagnostic {
    /// Returns [`Self::message`] as semantic [`Text`], preserving inline
    /// roles when [`Self::rich_message`] is set.
    #[must_use]
    pub fn message_text(&self) -> Text {
        self.rich_message
            .as_ref()
            .map_or_else(|| Text::plain(&self.message), |rich| rich.as_text().clone())
    }

    /// Returns [`Self::note`] as semantic [`Text`] when present, preserving
    /// inline roles when [`Self::rich_note`] is set.
    #[must_use]
    pub fn note_text(&self) -> Option<Text> {
        self.rich_note
            .as_ref()
            .map(|rich| rich.as_text().clone())
            .or_else(|| self.note.as_deref().map(Text::plain))
    }

    /// Sets [`Self::rich_message`] and synchronizes plain [`Self::message`].
    #[must_use]
    pub fn with_rich_message(mut self, text: impl Into<Text>) -> Self {
        let rich = RichText::new(text.into());
        self.message = rich.plain_text();
        self.rich_message = Some(rich);
        self
    }

    /// Sets [`Self::rich_note`] and synchronizes plain [`Self::note`].
    #[must_use]
    pub fn with_rich_note(mut self, text: impl Into<Text>) -> Self {
        let rich = RichText::new(text.into());
        self.note = Some(rich.plain_text());
        self.rich_note = Some(rich);
        self
    }
}

#[derive(Clone, Copy)]
enum ActiveSeverity {
    Error,
    Warn,
}

impl ActiveSeverity {
    const fn from_severity(severity: Severity) -> Option<Self> {
        match severity {
            Severity::Error => Some(Self::Error),
            Severity::Warn => Some(Self::Warn),
            Severity::Off => None,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warning",
        }
    }
}

fn active_diagnostics(diagnostics: &[Diagnostic]) -> Vec<(ActiveSeverity, &Diagnostic)> {
    diagnostics
        .iter()
        .filter_map(|diag| {
            ActiveSeverity::from_severity(diag.severity).map(|severity| (severity, diag))
        })
        .collect()
}

/// Projects `diagnostics` into a semantic [`Document`] suitable for terminal
/// output (ANSI-styled on TTYs or `--color always`, plain unwrapped lines when
/// piped).
#[must_use]
pub fn diagnostics_to_terminal_document(diagnostics: &[Diagnostic]) -> Document {
    let active = active_diagnostics(diagnostics);
    doc! {
        @if !active.is_empty() {
            p {
                @for (idx, (severity, diag)) in active.iter().enumerate() {
                    @if idx > 0 { br }
                    muted { #(diag.path) ":" #(diag.span.line) ":" #(diag.span.column) }
                    ": "
                    @match severity {
                        ActiveSeverity::Error => { error(severity.label()) }
                        ActiveSeverity::Warn => { warning(severity.label()) }
                    }
                    " [" id(&diag.rule_id) "]: " (diag.message_text())
                }
            }
        }
    }
}

/// Projects `diagnostics` into a semantic [`Document`] suitable for GFM
/// Markdown rendering via [`Document::to_markdown`].
#[must_use]
pub fn diagnostics_to_markdown_document(diagnostics: &[Diagnostic]) -> Document {
    let active = active_diagnostics(diagnostics);
    doc! {
        @if !active.is_empty() {
            ul {
                @for (severity, diag) in active {
                    (diagnostic_markdown_entry(severity, diag))
                }
            }
        }
    }
}

fn diagnostic_markdown_entry(severity: ActiveSeverity, diag: &Diagnostic) -> ListEntry {
    let head = text! {
        strong(severity.label())
        " [" code(&diag.rule_id) "] "
        code { #(diag.path) ":" #(diag.span.line) ":" #(diag.span.column) }
        ": "
        (diag.message_text())
    };
    let note = diag.note_text();
    let has_details = note.is_some() || !diag.related.is_empty();
    let details = doc! {
        @if has_details {
            ul {
                @if let Some(note) = note {
                    li { strong("note") ": " (note) }
                }
                @for rel in &diag.related {
                    li {
                        code { #(rel.path) ":" #(rel.span.line) ":" #(rel.span.column) }
                        ": "
                        (rel.message.as_str())
                    }
                }
            }
        }
    };
    ListEntry::new(head).nested(details)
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "lowercase")]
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
    /// GitHub Flavored Markdown with semantic inline roles and notes.
    Markdown,
}

impl OutputFormat {
    /// Accepted Luau string literals for `OutputFormat`.
    pub const LUAU_LITERALS: &[&str] = Self::NAMES;

    /// Parses a format flag (`terminal`, `github`, `json`, `sarif`, or
    /// `markdown`).
    ///
    /// # Errors
    ///
    /// Fails with [`KibanError::InvalidSetting`] when the format name is
    /// unknown.
    pub fn parse(raw: &str) -> Result<Self, KibanError> {
        Self::parse_str(raw).ok_or_else(|| {
            KibanError::invalid_setting(
                "format",
                raw,
                r#""terminal", "github", "json", "sarif", or "markdown""#,
            )
        })
    }
}

/// Writes diagnostics in terminal, GitHub Actions, JSON, SARIF, or Markdown
/// format.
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
        OutputFormat::Markdown => {
            let rendered = diagnostics_to_markdown_document(diagnostics).to_markdown();
            out.write_all(rendered.as_bytes())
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
