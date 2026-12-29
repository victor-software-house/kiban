//! UTF-8/UTF-16 range conversions, file URIs, and LSP type mapping.

use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

use kiban_core::{
    diagnostic::{Diagnostic as KibanDiagnostic, Span, TextEdit as KibanTextEdit},
    error::KibanError,
    fs_path::percent_decode,
    plan::{EditPlan, OrganizeImportsConfig, Severity},
};
use kiban_engine::imports::organize_imports_for_buffer;
use serde_json::{Value, json};

use super::proto::{
    CODE_ACTION_KIND_ORGANIZE_IMPORTS, CODE_ACTION_KIND_QUICKFIX, ChangeAnnotation, CodeAction,
    CodeActionResolveToken, DiagnosticRelatedInformation, DocumentChange, InitializeParams,
    Location, LspDiagnostic, LspTextEdit, Position, Range, SEVERITY_ERROR, SEVERITY_WARNING, Uri,
    WorkspaceEdit,
};

pub(super) fn resolve_workspace_root(
    params: &InitializeParams,
    override_root: Option<&Path>,
) -> Result<PathBuf, KibanError> {
    let root = override_root
        .map(Path::to_path_buf)
        .or_else(|| {
            params
                .workspace_folders
                .as_deref()
                .and_then(<[_]>::first)
                .and_then(|folder| uri_to_path(&folder.uri))
        })
        .or_else(|| params.root_uri.as_ref().and_then(uri_to_path))
        .map_or_else(
            || {
                env::current_dir()
                    .map_err(|err| KibanError::operation("cannot read current directory", err))
            },
            Ok,
        )?;
    Ok(canonical_or_raw(&root))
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

pub(super) fn path_to_uri(repo_root: &Path, rel_path: &str) -> Uri {
    let joined = repo_root.join(rel_path);
    let slashed = joined.to_string_lossy().replace('\\', "/");
    let (raw, is_unc) = slashed.strip_prefix("//?/UNC/").map_or_else(
        || {
            slashed.strip_prefix("//?/").map_or_else(
                || (slashed.clone(), false),
                |stripped| (stripped.to_owned(), false),
            )
        },
        |unc| (unc.to_owned(), true),
    );
    let has_drive = !is_unc
        && raw.as_bytes().get(1) == Some(&b':')
        && raw.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
    let mut encoded = String::from("file://");
    if !is_unc && !raw.starts_with('/') {
        encoded.push('/');
    }
    for (idx, &byte) in raw.as_bytes().iter().enumerate() {
        let is_drive_colon = has_drive && idx == 1 && byte == b':';
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                encoded.push(char::from(byte));
            }
            _ if is_drive_colon => encoded.push(':'),
            other => {
                use std::fmt::Write as _;
                let _ = write!(encoded, "%{other:02X}");
            }
        }
    }
    Uri::from_string(encoded)
}

pub(super) fn to_lsp_diagnostic(
    repo_root: &Path,
    source: &str,
    diag: &KibanDiagnostic,
) -> Option<LspDiagnostic> {
    let severity = match diag.severity {
        Severity::Error => SEVERITY_ERROR,
        Severity::Warn => SEVERITY_WARNING,
        Severity::Off => return None,
    };
    let range = span_to_range(source, diag);
    let message = match &diag.note {
        Some(note) if !note.is_empty() => format!("{} ({note})", diag.message),
        _ => diag.message.clone(),
    };
    let related_information = if diag.related.is_empty() {
        None
    } else {
        Some(
            diag.related
                .iter()
                .map(|rel| DiagnosticRelatedInformation {
                    location: Location {
                        uri: path_to_uri(repo_root, &rel.path),
                        range: line_col_span_to_range(rel.span),
                    },
                    message: rel.message.clone(),
                })
                .collect(),
        )
    };
    Some(LspDiagnostic {
        range,
        severity: Some(severity),
        code: Some(diag.rule_id.clone()),
        source: Some("kiban".to_owned()),
        message,
        related_information,
    })
}

pub(super) fn quick_fix_actions(
    repo_root: &Path,
    uri: &Uri,
    source: &str,
    diagnostics: &[KibanDiagnostic],
    requested_range: Range,
) -> Vec<CodeAction> {
    let content_hash = blake3::hash(source.as_bytes()).to_hex().to_string();
    let mut ranked: Vec<(usize, usize, usize, &KibanDiagnostic)> = Vec::new();
    for (idx, diag) in diagnostics.iter().enumerate() {
        if diag.fix.is_none() {
            continue;
        }
        let diag_range = span_to_range(source, diag);
        if !ranges_overlap(diag_range, requested_range) {
            continue;
        }
        let span_len = diag.span.byte_end.saturating_sub(diag.span.byte_start);
        ranked.push((span_len, diag.span.byte_start, idx, diag));
    }
    // Sort by tightest span first so innermost actions appear at the top.
    ranked.sort_by_key(|&(len, start, idx, _)| (len, start, idx));

    let mut actions = Vec::with_capacity(ranked.len());
    for (_, _, idx, diag) in ranked {
        let lsp_diag = to_lsp_diagnostic(repo_root, source, diag);
        actions.push(CodeAction {
            title: format!("Fix [{}]: {}", diag.rule_id, diag.message),
            action_category: Some(CODE_ACTION_KIND_QUICKFIX.to_owned()),
            diagnostics: lsp_diag.map(|item| vec![item]),
            edit: None,
            is_preferred: Some(true),
            resolve_token: Some(CodeActionResolveToken {
                uri: uri.clone(),
                expected_content_hash: content_hash.clone(),
                diagnostic_index: Some(idx),
                action_category: None,
                extract_rel_path: None,
                extract_symbols: None,
                extract_target_path: None,
            }),
        });
    }
    actions
}

pub(super) struct CodeActionDoc<'a> {
    pub(super) uri: &'a Uri,
    pub(super) rel_path: &'a str,
    pub(super) source: &'a str,
    pub(super) diagnostics: &'a [KibanDiagnostic],
}

pub(super) fn build_code_actions(
    repo_root: &Path,
    doc: &CodeActionDoc<'_>,
    requested_range: Range,
    only: Option<&[String]>,
    organize_cfg: &OrganizeImportsConfig,
) -> Vec<CodeAction> {
    let wants_quickfix = only.is_none_or(|kinds| {
        kinds.is_empty()
            || kinds.iter().any(|kind| {
                kind == CODE_ACTION_KIND_QUICKFIX
                    || kind.starts_with("quickfix.")
                    || kind.is_empty()
            })
    });
    let explicit_organize = only.is_some_and(|kinds| {
        kinds
            .iter()
            .any(|kind| kind == CODE_ACTION_KIND_ORGANIZE_IMPORTS || kind == "source")
    });
    let mut actions = if wants_quickfix {
        quick_fix_actions(
            repo_root,
            doc.uri,
            doc.source,
            doc.diagnostics,
            requested_range,
        )
    } else {
        Vec::new()
    };
    if explicit_organize || (wants_quickfix && organize_cfg.enabled) {
        let effective = OrganizeImportsConfig {
            enabled: true,
            ..organize_cfg.clone()
        };
        if let Some(org_action) =
            organize_imports_action(doc.uri, doc.rel_path, doc.source, &effective)
        {
            actions.push(org_action);
        }
    }
    actions
}

pub(super) fn organize_imports_action(
    uri: &Uri,
    rel_path: &str,
    source: &str,
    config: &OrganizeImportsConfig,
) -> Option<CodeAction> {
    let outcome = organize_imports_for_buffer(rel_path, source, config).ok()??;
    let edits: Vec<LspTextEdit> = outcome
        .file_plan
        .edits
        .iter()
        .map(|edit| LspTextEdit {
            range: Range {
                start: byte_offset_to_position(source, edit.start),
                end: byte_offset_to_position(source, edit.end),
            },
            new_text: edit.replacement.clone(),
            annotation_id: None,
        })
        .collect();
    if edits.is_empty() {
        return None;
    }
    let content_hash = blake3::hash(source.as_bytes()).to_hex().to_string();
    let mut changes = BTreeMap::new();
    changes.insert(uri.clone(), edits);
    Some(CodeAction {
        title: "Organize imports".to_owned(),
        action_category: Some(CODE_ACTION_KIND_ORGANIZE_IMPORTS.to_owned()),
        diagnostics: None,
        is_preferred: Some(true),
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            change_annotations: None,
        }),
        resolve_token: Some(CodeActionResolveToken {
            uri: uri.clone(),
            expected_content_hash: content_hash,
            diagnostic_index: None,
            action_category: Some(CODE_ACTION_KIND_ORGANIZE_IMPORTS.to_owned()),
            extract_rel_path: None,
            extract_symbols: None,
            extract_target_path: None,
        }),
    })
}

pub(super) fn resolve_code_action(
    uri: &Uri,
    rel_path: &str,
    source: &str,
    diagnostics: &[KibanDiagnostic],
    organize_cfg: &OrganizeImportsConfig,
    mut action: CodeAction,
) -> CodeAction {
    if let Some(token) = action.resolve_token.as_ref() {
        let current_hash = blake3::hash(source.as_bytes()).to_hex();
        action.edit = if current_hash.as_str() != token.expected_content_hash.as_str() {
            None
        } else if token.action_category.as_deref() == Some(CODE_ACTION_KIND_ORGANIZE_IMPORTS) {
            action.edit.or_else(|| {
                let effective = OrganizeImportsConfig {
                    enabled: true,
                    ..organize_cfg.clone()
                };
                organize_imports_action(uri, rel_path, source, &effective)
                    .and_then(|built| built.edit)
            })
        } else {
            token
                .diagnostic_index
                .and_then(|idx| diagnostics.get(idx))
                .and_then(|diag| diag.fix.as_ref())
                .filter(|fix| source.get(fix.byte_start..fix.byte_end).is_some())
                .map(|fix| {
                    let mut changes = BTreeMap::new();
                    changes.insert(uri.clone(), vec![text_edit_to_lsp(source, fix)]);
                    WorkspaceEdit {
                        changes: Some(changes),
                        document_changes: None,
                        change_annotations: None,
                    }
                })
        };
    }
    action
}

pub(super) fn edit_plan_to_workspace_edit(
    repo_root: &Path,
    sources: &BTreeMap<String, String>,
    plan: &EditPlan,
) -> WorkspaceEdit {
    let has_new_file = plan.files.iter().any(|file_plan| file_plan.is_new_file);
    let mut changes: BTreeMap<Uri, Vec<LspTextEdit>> = BTreeMap::new();
    let mut doc_changes: Vec<DocumentChange> = Vec::new();

    for file_plan in &plan.files {
        let rel = file_plan.file_path.to_string_lossy().replace('\\', "/");
        let uri = path_to_uri(repo_root, &rel);
        let source = if file_plan.is_new_file {
            ""
        } else {
            let Some(existing) = sources.get(&rel) else {
                continue;
            };
            existing.as_str()
        };
        let annotation_id = has_new_file.then(|| "kiban-refactor".to_owned());
        let edits: Vec<LspTextEdit> = file_plan
            .edits
            .iter()
            .map(|edit| LspTextEdit {
                range: Range {
                    start: byte_offset_to_position(source, edit.start),
                    end: byte_offset_to_position(source, edit.end),
                },
                new_text: edit.replacement.clone(),
                annotation_id: annotation_id.clone(),
            })
            .collect();
        if has_new_file {
            if file_plan.is_new_file {
                doc_changes.push(DocumentChange::create_file_annotated(
                    uri.clone(),
                    "kiban-refactor",
                ));
            }
            doc_changes.push(DocumentChange::text_document_edit(uri, edits));
        } else {
            changes.insert(uri, edits);
        }
    }

    if has_new_file {
        let change_annotations = BTreeMap::from([(
            "kiban-refactor".to_owned(),
            ChangeAnnotation {
                label: "Apply Kiban refactoring".to_owned(),
                needs_confirmation: true,
            },
        )]);
        WorkspaceEdit {
            changes: None,
            document_changes: Some(doc_changes),
            change_annotations: Some(change_annotations),
        }
    } else {
        WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            change_annotations: None,
        }
    }
}

/// Converts a pure [`EditPlan`] into an LSP 3.17 `WorkspaceEdit` JSON value so
/// CLI `kiban refactor` and `kiban lsp` code actions produce identical edits.
#[must_use]
pub fn edit_plan_to_workspace_edit_json(
    repo_root: &Path,
    sources: &BTreeMap<String, String>,
    plan: &EditPlan,
) -> Value {
    let ws_edit = edit_plan_to_workspace_edit(repo_root, sources, plan);
    serde_json::to_value(ws_edit).unwrap_or_else(|_| json!({ "changes": {} }))
}

pub(super) fn position_to_byte_offset(source: &str, pos: Position) -> usize {
    let mut line = 0u32;
    let mut col_utf16 = 0u32;
    for (byte_idx, ch) in source.char_indices() {
        if line == pos.line && col_utf16 >= pos.character {
            return byte_idx;
        }
        if ch == '\n' {
            if line == pos.line {
                return byte_idx;
            }
            line = line.saturating_add(1);
            col_utf16 = 0;
        } else {
            let width = u32::try_from(ch.len_utf16()).unwrap_or(1);
            col_utf16 = col_utf16.saturating_add(width);
        }
    }
    source.len()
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
        annotation_id: None,
    }
}

pub(super) fn byte_offset_to_position(source: &str, byte_offset: usize) -> Position {
    let clamped = source.floor_char_boundary(byte_offset);
    let prefix = source.get(..clamped).unwrap_or(source);
    let mut line = 0u32;
    let mut col_utf16 = 0usize;
    for ch in prefix.chars() {
        if ch == '\n' {
            line = line.saturating_add(1);
            col_utf16 = 0;
        } else {
            col_utf16 += ch.len_utf16();
        }
    }
    let character = u32::try_from(col_utf16).unwrap_or(u32::MAX);
    Position { line, character }
}

pub(super) fn span_to_range(source: &str, diag: &KibanDiagnostic) -> Range {
    if diag.span.byte_end > diag.span.byte_start && diag.span.byte_end <= source.len() {
        return Range {
            start: byte_offset_to_position(source, diag.span.byte_start),
            end: byte_offset_to_position(source, diag.span.byte_end),
        };
    }
    line_col_span_to_range(diag.span)
}

fn line_col_span_to_range(span: Span) -> Range {
    let start_line = u32::try_from(span.line.saturating_sub(1)).unwrap_or(0);
    let start_char = u32::try_from(span.column.saturating_sub(1)).unwrap_or(0);
    let end_line = u32::try_from(span.end_line.saturating_sub(1)).unwrap_or(start_line);
    let end_char = u32::try_from(span.end_column.saturating_sub(1)).unwrap_or(start_char);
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
            annotation_id: None,
        }
    }
}

pub(super) fn ranges_overlap(a: Range, b: Range) -> bool {
    !(a.end < b.start || b.end < a.start)
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn canonical_or_parent(path: &Path) -> PathBuf {
    path.canonicalize()
        .ok()
        .or_else(|| {
            let (parent, name) = (path.parent()?, path.file_name()?);
            Some(parent.canonicalize().ok()?.join(name))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests;
