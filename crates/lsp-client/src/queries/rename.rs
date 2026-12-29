//! LSP `prepareRename`, `rename`, and structured hover type extraction.

#[cfg(test)]
mod tests;

use std::path::Path;

use kiban_core::error::KibanError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::transport::{LspConnection, file_uri_to_rel_path};

/// Validated rename target returned by `textDocument/prepareRename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedRename {
    /// Current identifier text when supplied by the language server.
    pub placeholder: String,
    /// 0-based start line.
    pub start_line: u32,
    /// 0-based start column under negotiated encoding.
    pub start_char: u32,
    /// 0-based end line.
    pub end_line: u32,
    /// 0-based end column under negotiated encoding.
    pub end_char: u32,
}

/// One text replacement decoded from an LSP `WorkspaceEdit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceTextEdit {
    /// Repository-relative POSIX path (or decoded path when outside repo).
    pub path: String,
    /// 0-based start line.
    pub start_line: u32,
    /// 0-based start column under negotiated encoding.
    pub start_char: u32,
    /// 0-based end line.
    pub end_line: u32,
    /// 0-based end column under negotiated encoding.
    pub end_char: u32,
    /// Replacement UTF-8 text.
    pub new_text: String,
}

/// Queries `textDocument/prepareRename` at 0-based `(line, character)`.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_prepare_rename(
    conn: &mut LspConnection,
    uri: &str,
    line: u32,
    character: u32,
) -> Result<Option<PreparedRename>, KibanError> {
    let val = conn.request(
        "textDocument/prepareRename",
        &json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character }
        }),
    )?;
    Ok(decode_prepared_rename(&val, line, character))
}

/// Queries `textDocument/rename` at 0-based `(line, character)` for `new_name`.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_rename(
    conn: &mut LspConnection,
    uri: &str,
    line: u32,
    character: u32,
    new_name: &str,
    repo_root: &Path,
) -> Result<Vec<WorkspaceTextEdit>, KibanError> {
    let val = conn.request(
        "textDocument/rename",
        &json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character },
            "newName": new_name
        }),
    )?;
    Ok(decode_workspace_edits(&val, repo_root))
}

pub(super) fn decode_prepared_rename(
    val: &Value,
    fallback_line: u32,
    fallback_char: u32,
) -> Option<PreparedRename> {
    match (
        val.is_null(),
        val.get("defaultBehavior").and_then(Value::as_bool),
    ) {
        (true, _) => None,
        (false, Some(true)) => Some(PreparedRename {
            placeholder: String::new(),
            start_line: fallback_line,
            start_char: fallback_char,
            end_line: fallback_line,
            end_char: fallback_char,
        }),
        (false, _) => {
            let range = val.get("range").unwrap_or(val);
            let (start_line, start_char, end_line, end_char) = decode_range_coords(range)?;
            let placeholder = val
                .get("placeholder")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            Some(PreparedRename {
                placeholder,
                start_line,
                start_char,
                end_line,
                end_char,
            })
        }
    }
}

pub(super) fn decode_workspace_edits(val: &Value, repo_root: &Path) -> Vec<WorkspaceTextEdit> {
    let mut edits = Vec::new();
    if let Some(doc_changes) = val.get("documentChanges").and_then(Value::as_array) {
        for item in doc_changes {
            if let Some(uri) = item
                .get("textDocument")
                .and_then(|td| td.get("uri"))
                .and_then(Value::as_str)
            {
                let path = file_uri_to_rel_path(uri, repo_root);
                append_text_edits(
                    &path,
                    item.get("edits").and_then(Value::as_array),
                    &mut edits,
                );
            }
        }
        return edits;
    }
    if let Some(changes) = val.get("changes").and_then(Value::as_object) {
        for (uri, list) in changes {
            let path = file_uri_to_rel_path(uri, repo_root);
            append_text_edits(&path, list.as_array(), &mut edits);
        }
    }
    edits
}

fn append_text_edits(path: &str, raw_edits: Option<&Vec<Value>>, out: &mut Vec<WorkspaceTextEdit>) {
    for edit in raw_edits.into_iter().flatten() {
        let Some(range) = edit.get("range") else {
            continue;
        };
        let Some((start_line, start_char, end_line, end_char)) = decode_range_coords(range) else {
            continue;
        };
        let Some(new_text) = edit.get("newText").and_then(Value::as_str) else {
            continue;
        };
        out.push(WorkspaceTextEdit {
            path: path.to_owned(),
            start_line,
            start_char,
            end_line,
            end_char,
            new_text: new_text.to_owned(),
        });
    }
}

fn decode_range_coords(range: &Value) -> Option<(u32, u32, u32, u32)> {
    let start = range.get("start")?;
    let end = range.get("end")?;
    let start_line = u32::try_from(start.get("line")?.as_u64()?).ok()?;
    let start_char = u32::try_from(start.get("character")?.as_u64()?).ok()?;
    let end_line = u32::try_from(end.get("line")?.as_u64()?).ok()?;
    let end_char = u32::try_from(end.get("character")?.as_u64()?).ok()?;
    Some((start_line, start_char, end_line, end_char))
}

/// Extracts a clean type string from common language-server hover snippets.
///
/// Handles fenced code blocks and declaration forms emitted by Rust,
/// TypeScript, Go, and Python language servers (for example `let mut total:
/// i64`, `(local var) count: number`, `var sum int64`, or bare `String`).
#[must_use]
pub(super) fn extract_type_from_hover(raw: &str) -> String {
    let block_heads = collect_hover_block_heads(raw);
    if let Some(decl_ty) = block_heads
        .iter()
        .find_map(|line| extract_declaration_annotation(line))
    {
        return decl_ty;
    }
    match block_heads.as_slice() {
        [single] if !is_non_value_declaration(single) => {
            single.trim().trim_end_matches(';').trim().to_owned()
        }
        _ => String::new(),
    }
}

fn collect_hover_block_heads(raw: &str) -> Vec<&str> {
    let mut heads = Vec::new();
    let has_fence = raw.contains("```");
    let mut in_fence = false;
    let mut need_head = !has_fence;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            need_head = in_fence;
            continue;
        }
        if need_head
            && (in_fence || !has_fence)
            && !trimmed.is_empty()
            && !trimmed.starts_with("//")
            && !trimmed.starts_with('#')
        {
            heads.push(trimmed);
            need_head = false;
        }
    }
    heads
}

fn strip_rust_visibility(text: &str) -> &str {
    text.strip_prefix("pub(")
        .and_then(|rest| rest.split_once(')').map(|(_, tail)| tail))
        .or_else(|| text.strip_prefix("pub "))
        .unwrap_or(text)
        .trim_start()
}

fn is_non_value_declaration(line: &str) -> bool {
    let trimmed = strip_rust_visibility(line.trim());
    [
        "fn ",
        "async fn ",
        "unsafe fn ",
        "const fn ",
        "const ",
        "static ",
        "let ",
        "var ",
        "field ",
        "struct ",
        "enum ",
        "trait ",
        "impl ",
        "mod ",
        "type ",
        "func ",
        "function ",
        "class ",
        "interface ",
    ]
    .iter()
    .any(|kw| trimmed.starts_with(kw))
}

fn extract_declaration_annotation(line: &str) -> Option<String> {
    let cleaned = line.trim().trim_end_matches(';').trim();
    if cleaned.is_empty() {
        return None;
    }
    if let Some(go_rest) = cleaned
        .strip_prefix("var ")
        .or_else(|| cleaned.strip_prefix("field "))
        .or_else(|| cleaned.strip_prefix("const "))
        .filter(|rest| !rest.contains(':'))
        && let Some((_, ty_part)) = go_rest.trim().split_once(char::is_whitespace)
    {
        let ty = strip_top_level_initializer(ty_part).trim();
        return (!ty.is_empty() && !ty.starts_with("untyped ") && ty != "untyped")
            .then(|| ty.to_owned());
    }
    if let Some((lhs, rhs)) = split_top_level_colon(cleaned) {
        let lhs_trim = strip_rust_visibility(lhs.trim());
        let looks_like_binding = lhs_trim.starts_with("let ")
            || lhs_trim.starts_with("const ")
            || lhs_trim.starts_with("static ")
            || lhs_trim.starts_with("mut ")
            || lhs_trim.starts_with('(')
            || is_simple_ident(lhs_trim);
        if looks_like_binding {
            let rhs_clean = strip_top_level_initializer(rhs).trim();
            if !rhs_clean.is_empty() {
                return Some(rhs_clean.to_owned());
            }
        }
    }
    None
}

fn strip_top_level_initializer(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|p| bytes.get(p).copied());
        match b {
            b'(' | b'<' | b'[' | b'{' => depth += 1,
            b'>' if matches!(prev, Some(b'=' | b'-')) => {}
            b')' | b'>' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'=' if depth == 0 && bytes.get(idx + 1) != Some(&b'>') => {
                return text.get(..idx).unwrap_or(text);
            }
            _ => {}
        }
    }
    text
}

fn split_top_level_colon(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        match bytes.get(idx).copied() {
            Some(b'(' | b'<' | b'[' | b'{') => depth += 1,
            Some(b')' | b'>' | b']' | b'}') => depth = depth.saturating_sub(1),
            Some(b':') if depth == 0 => {
                if bytes.get(idx + 1) == Some(&b':') {
                    idx += 2;
                    continue;
                }
                return Some((text.get(..idx)?, text.get(idx + 1..)?));
            }
            _ => {}
        }
        idx += 1;
    }
    None
}

fn is_simple_ident(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}
