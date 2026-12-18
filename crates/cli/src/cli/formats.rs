//! Output formats registered on `kiban`'s [`ctl_core::App`]: `terminal`,
//! `github`, and `json`.

use std::io::{self, Write as _};

use ctl_core::format::{Format, FormatName, Formats, Output, Sink};
use kiban_core::diagnostic::{Diagnostic, OutputFormat, write_diagnostics};
use serde_json::Value;

/// `--format terminal` name.
pub(crate) const TERMINAL_NAME: FormatName = FormatName::new("terminal");

/// `--format github` name.
pub(crate) const GITHUB_NAME: FormatName = FormatName::new("github");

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
        "Plain diagnostics and human text"
    }

    fn machine(&self) -> bool {
        false
    }

    fn write(&self, output: &Output<'_>, sink: &mut Sink<'_>) -> io::Result<()> {
        let text = sink.render(output.document());
        sink.write_all(text.as_bytes())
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

/// Builds the format registry for `kiban` (`terminal`, `github`, `json`).
#[must_use]
pub(crate) fn kiban_formats() -> Formats {
    Formats::builtin()
        .remove(FormatName::PRETTY)
        .remove(FormatName::TSV)
        .remove(FormatName::CSV)
        .remove(FormatName::MARKDOWN)
        .add(&TERMINAL)
        .add(&GITHUB)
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
