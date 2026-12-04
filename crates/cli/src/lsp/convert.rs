//! UTF-8/UTF-16 range conversions, file URIs, and LSP type mapping.

use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

use kiban_core::diagnostic::{Diagnostic as KibanDiagnostic, TextEdit as KibanTextEdit};
use kiban_core::error::KibanError;
use kiban_core::plan::Severity;
use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic as LspDiagnostic,
    DiagnosticSeverity, InitializeParams, NumberOrString, Position, Range, TextEdit as LspTextEdit,
    Uri, WorkspaceEdit,
};

pub(super) fn resolve_workspace_root(
    params: &InitializeParams,
    override_root: Option<&Path>,
) -> Result<PathBuf, KibanError> {
    if let Some(root) = override_root {
        return Ok(canonical_or_raw(root));
    }
    if let Some(folders) = &params.workspace_folders
        && let Some(first) = folders.first()
        && let Some(path) = uri_to_path(&first.uri)
    {
        return Ok(canonical_or_raw(&path));
    }
    #[expect(
        deprecated,
        reason = "LSP clients may still send root_uri when workspaceFolders is omitted"
    )]
    if let Some(root_uri) = &params.root_uri
        && let Some(path) = uri_to_path(root_uri)
    {
        return Ok(canonical_or_raw(&path));
    }
    let cwd = env::current_dir()
        .map_err(|err| KibanError::Eval(format!("cannot read current directory: {err}")))?;
    Ok(canonical_or_raw(&cwd))
}

pub(super) fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let raw = uri.as_str();
    let rest = raw.strip_prefix("file://")?;
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path_part.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path_part)?;
    Some(PathBuf::from(decoded))
}

pub(super) fn rel_path_for_uri(repo_root: &Path, uri: &Uri) -> Option<String> {
    let full = uri_to_path(uri)?;
    let normalized = canonical_or_parent(&full);
    let stripped = normalized
        .strip_prefix(repo_root)
        .or_else(|_| full.strip_prefix(repo_root))
        .ok()?;
    let rel = stripped
        .components()
        .map(|comp| comp.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    (!rel.is_empty()).then_some(rel)
}

pub(super) fn to_lsp_diagnostic(source: &str, diag: &KibanDiagnostic) -> Option<LspDiagnostic> {
    let severity = match diag.severity {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warn => DiagnosticSeverity::WARNING,
        Severity::Off => return None,
    };
    let range = span_to_range(source, diag);
    let message = match &diag.note {
        Some(note) if !note.is_empty() => format!("{} ({note})", diag.message),
        _ => diag.message.clone(),
    };
    Some(LspDiagnostic {
        range,
        severity: Some(severity),
        code: Some(NumberOrString::String(diag.rule_id.clone())),
        source: Some("kiban".to_owned()),
        message,
        ..LspDiagnostic::default()
    })
}

pub(super) fn quick_fix_actions(
    uri: &Uri,
    source: &str,
    diagnostics: &[KibanDiagnostic],
    requested_range: Range,
) -> Vec<CodeActionOrCommand> {
    let mut actions = Vec::new();
    for diag in diagnostics {
        let Some(fix) = &diag.fix else {
            continue;
        };
        let diag_range = span_to_range(source, diag);
        if !ranges_overlap(diag_range, requested_range) {
            continue;
        }
        let lsp_edit = text_edit_to_lsp(source, fix);
        #[expect(
            clippy::mutable_key_type,
            reason = "lsp_types::WorkspaceEdit::changes is typed as HashMap<Uri, Vec<TextEdit>>"
        )]
        let mut changes = HashMap::new();
        changes.insert(uri.clone(), vec![lsp_edit]);
        let lsp_diag = to_lsp_diagnostic(source, diag);
        let action = CodeAction {
            title: format!("Fix [{}]: {}", diag.rule_id, diag.message),
            kind: Some(CodeActionKind::QUICKFIX),
            diagnostics: lsp_diag.map(|item| vec![item]),
            edit: Some(WorkspaceEdit {
                changes: Some(changes),
                ..WorkspaceEdit::default()
            }),
            is_preferred: Some(true),
            ..CodeAction::default()
        };
        actions.push(CodeActionOrCommand::CodeAction(action));
    }
    actions
}

pub(super) fn full_document_edit(original: &str, formatted: String) -> LspTextEdit {
    let end = byte_offset_to_position(original, original.len());
    LspTextEdit {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end,
        },
        new_text: formatted,
    }
}

pub(super) fn byte_offset_to_position(source: &str, byte_offset: usize) -> Position {
    let clamped = clamp_char_boundary(source, byte_offset);
    let prefix = &source[..clamped];
    let mut line = 0u32;
    let mut last_line_start = 0usize;
    for (idx, ch) in prefix.char_indices() {
        if ch == '\n' {
            line = line.saturating_add(1);
            last_line_start = idx + 1;
        }
    }
    let col_utf16: usize = prefix[last_line_start..].chars().map(char::len_utf16).sum();
    let character = u32::try_from(col_utf16).unwrap_or(u32::MAX);
    Position { line, character }
}

fn span_to_range(source: &str, diag: &KibanDiagnostic) -> Range {
    if diag.span.byte_end > diag.span.byte_start && diag.span.byte_end <= source.len() {
        return Range {
            start: byte_offset_to_position(source, diag.span.byte_start),
            end: byte_offset_to_position(source, diag.span.byte_end),
        };
    }
    let start_line = u32::try_from(diag.span.line.saturating_sub(1)).unwrap_or(0);
    let start_char = u32::try_from(diag.span.column.saturating_sub(1)).unwrap_or(0);
    let end_line = u32::try_from(diag.span.end_line.saturating_sub(1)).unwrap_or(start_line);
    let end_char = u32::try_from(diag.span.end_column.saturating_sub(1)).unwrap_or(start_char);
    Range {
        start: Position {
            line: start_line,
            character: start_char,
        },
        end: Position {
            line: end_line,
            character: end_char,
        },
    }
}

fn text_edit_to_lsp(source: &str, edit: &KibanTextEdit) -> LspTextEdit {
    Range {
        start: byte_offset_to_position(source, edit.byte_start),
        end: byte_offset_to_position(source, edit.byte_end),
    }
    .into_edit(edit.replacement.clone())
}

trait IntoEdit {
    fn into_edit(self, new_text: String) -> LspTextEdit;
}

impl IntoEdit for Range {
    fn into_edit(self, new_text: String) -> LspTextEdit {
        LspTextEdit {
            range: self,
            new_text,
        }
    }
}

fn ranges_overlap(a: Range, b: Range) -> bool {
    !(a.end < b.start || b.end < a.start)
}

fn clamp_char_boundary(source: &str, offset: usize) -> usize {
    let mut pos = offset.min(source.len());
    while pos > 0 && !source.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn canonical_or_parent(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canon_parent) = parent.canonicalize()
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            let hi = hex_nibble(bytes[idx + 1])?;
            let lo = hex_nibble(bytes[idx + 2])?;
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
