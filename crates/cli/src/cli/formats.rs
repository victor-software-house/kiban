//! Output formats registered on `kiban`'s [`ctl_core::App`]: `terminal`,
//! `markdown`, `github`, `ai`, `sarif`, and `json`.

use std::{
    fmt::Write as _,
    io::{self, Write as _},
};

use ctl_core::format::{Format, FormatName, Formats, MARKDOWN, Output, Sink};
use kiban_core::{
    diagnostic::{Diagnostic, OutputFormat, write_diagnostics},
    plan::Severity,
};
use serde_json::Value;

/// `--format terminal` name.
pub(crate) const TERMINAL_NAME: FormatName = FormatName::new("terminal");

/// `--format github` name.
pub(crate) const GITHUB_NAME: FormatName = FormatName::new("github");

/// `--format ai` name.
pub(crate) const AI_NAME: FormatName = FormatName::new("ai");

/// `--format sarif` name.
pub(crate) const SARIF_NAME: FormatName = FormatName::new("sarif");

/// Default approximate token cap (4 chars per token) for `--format ai`.
const AI_DEFAULT_CHAR_BUDGET: usize = 3_200;

/// Human-readable terminal format used as `kiban`'s default on both terminals
/// and pipes.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TerminalFormat;

/// Static instance of [`TerminalFormat`].
pub(crate) static TERMINAL: TerminalFormat = TerminalFormat;

impl Format for TerminalFormat {
    fn name(&self) -> FormatName {
        TERMINAL_NAME
    }

    fn about(&self) -> &'static str {
        "Diagnostics and human text, optionally coloured"
    }

    fn machine(&self) -> bool {
        false
    }

    fn write(&self, output: &Output<'_>, sink: &mut Sink<'_>) -> io::Result<()> {
        let text = sink.render_error(output.document());
        sink.write_all(text.as_bytes())
    }
}

/// GitHub Flavored Markdown format preserving semantic diagnostic roles and
/// notes without ANSI escapes.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MarkdownDiagFormat;

/// Static instance of [`MarkdownDiagFormat`].
pub(crate) static MARKDOWN_DIAG: MarkdownDiagFormat = MarkdownDiagFormat;

impl Format for MarkdownDiagFormat {
    fn name(&self) -> FormatName {
        FormatName::MARKDOWN
    }

    fn about(&self) -> &'static str {
        "GitHub Flavored Markdown with semantic inline roles and notes. Never contains ANSI"
    }

    fn write(&self, output: &Output<'_>, sink: &mut Sink<'_>) -> io::Result<()> {
        if let Some(diagnostics) = extract_diagnostics(output) {
            return write_diagnostics(&diagnostics, OutputFormat::Markdown, sink);
        }
        MARKDOWN.write(output, sink)
    }
}

/// GitHub Actions workflow annotation format (`::error
/// file=...,line=...::...`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GithubFormat;

/// Static instance of [`GithubFormat`].
pub(crate) static GITHUB: GithubFormat = GithubFormat;

impl Format for GithubFormat {
    fn name(&self) -> FormatName {
        GITHUB_NAME
    }

    fn about(&self) -> &'static str {
        "GitHub Actions workflow annotations. Never contains ANSI"
    }

    fn write(&self, output: &Output<'_>, sink: &mut Sink<'_>) -> io::Result<()> {
        if let Some(diagnostics) = extract_diagnostics(output) {
            return write_diagnostics(&diagnostics, OutputFormat::Github, sink);
        }
        let text = sink.render(output.document());
        sink.write_all(text.as_bytes())
    }
}

/// Concise, token-bounded text format tailored for agent consumption.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AiFormat;

/// Static instance of [`AiFormat`].
pub(crate) static AI: AiFormat = AiFormat;

impl Format for AiFormat {
    fn name(&self) -> FormatName {
        AI_NAME
    }

    fn about(&self) -> &'static str {
        "Concise token-bounded agent summary with relative paths and next steps"
    }

    fn machine(&self) -> bool {
        false
    }

    fn write(&self, output: &Output<'_>, sink: &mut Sink<'_>) -> io::Result<()> {
        if let Some(diagnostics) = extract_diagnostics(output) {
            let rendered = render_ai_diagnostics(&diagnostics, AI_DEFAULT_CHAR_BUDGET);
            return sink.write_all(rendered.as_bytes());
        }
        let text = sink.render(output.document());
        let bounded = truncate_ai_text(&text, AI_DEFAULT_CHAR_BUDGET);
        sink.write_all(bounded.as_bytes())
    }
}

/// Renders diagnostics in compact, token-bounded agent format.
#[must_use]
pub(crate) fn render_ai_diagnostics(diagnostics: &[Diagnostic], char_budget: usize) -> String {
    if diagnostics.is_empty() {
        return "status: ok (0 findings)\n".to_owned();
    }
    let errors = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    let warnings = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warn)
        .count();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "findings: total={} errors={errors} warnings={warnings}",
        diagnostics.len()
    );
    let mut fixable = 0usize;
    for (emitted, diag) in diagnostics.iter().enumerate() {
        if diag.fix.is_some() {
            fixable += 1;
        }
        let sev = match diag.severity {
            Severity::Error => "ERR",
            Severity::Warn => "WARN",
            Severity::Off => "OFF",
        };
        let mut line = format!(
            "- [{sev}] {} {}:{}:{} {}",
            diag.rule_id, diag.path, diag.span.line, diag.span.column, diag.message
        );
        if let Some(note) = &diag.note {
            let _ = write!(line, " | hint: {note}");
        }
        line.push('\n');
        if out.len() + line.len() + 96 > char_budget && emitted > 0 {
            let remaining = diagnostics.len().saturating_sub(emitted);
            let _ = writeln!(
                out,
                "... (+{remaining} more findings truncated to token budget)"
            );
            break;
        }
        out.push_str(&line);
    }
    if fixable > 0 {
        let _ = writeln!(
            out,
            "next: run `kiban check --fix --dry-run` to preview {fixable} fix(es)"
        );
    }
    out
}

fn truncate_ai_text(text: &str, char_budget: usize) -> String {
    if text.len() <= char_budget {
        return text.to_owned();
    }
    let mut out = String::with_capacity(char_budget + 64);
    for line in text.lines() {
        if out.len() + line.len() + 64 > char_budget && !out.is_empty() {
            out.push_str("... (truncated to token budget)\n");
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Static Analysis Results Interchange Format (SARIF) 2.1.0 JSON format.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SarifFormat;

/// Static instance of [`SarifFormat`].
pub(crate) static SARIF: SarifFormat = SarifFormat;

impl Format for SarifFormat {
    fn name(&self) -> FormatName {
        SARIF_NAME
    }

    fn about(&self) -> &'static str {
        "Static Analysis Results Interchange Format (SARIF) 2.1.0 JSON"
    }

    fn write(&self, output: &Output<'_>, sink: &mut Sink<'_>) -> io::Result<()> {
        let diagnostics = extract_diagnostics(output).unwrap_or_default();
        write_diagnostics(&diagnostics, OutputFormat::Sarif, sink)
    }
}

/// Builds the format registry for `kiban` (`terminal`, `markdown`, `github`,
/// `ai`, `sarif`, `json`).
#[must_use]
pub(crate) fn kiban_formats() -> Formats {
    Formats::builtin()
        .remove(FormatName::PRETTY)
        .remove(FormatName::TSV)
        .remove(FormatName::CSV)
        .remove(FormatName::MARKDOWN)
        .add(&TERMINAL)
        .add(&MARKDOWN_DIAG)
        .add(&GITHUB)
        .add(&AI)
        .add(&SARIF)
        .terminal_default(TERMINAL_NAME)
        .piped_default(TERMINAL_NAME)
        .stream_default(FormatName::JSON)
}

fn extract_diagnostics(output: &Output<'_>) -> Option<Vec<Diagnostic>> {
    let value = serde_json::to_value(output.payload()).ok()?;
    match value {
        Value::Array(_) => serde_json::from_value::<Vec<Diagnostic>>(value).ok(),
        Value::Object(mut map) => {
            let diags = map.remove("diagnostics")?;
            serde_json::from_value::<Vec<Diagnostic>>(diags).ok()
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
    }
}
