//! Candidate-only protocol 3.17 query wrappers and response decoders.

use std::path::Path;

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    plan::Severity,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    encoding::{OffsetEncoding, position_to_byte_offset},
    transport::{LspConnection, file_uri_to_rel_path},
};

/// One decoded relative semantic token from `textDocument/semanticTokens/full`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticTokenHit {
    /// 0-based line index.
    pub line: u32,
    /// 0-based start column under negotiated encoding.
    pub start_char: u32,
    /// Token length under negotiated encoding.
    pub length: u32,
    /// Legend token class index.
    pub token_index: u32,
    /// Legend modifier bitmask.
    pub modifiers_bitset: u32,
}

/// One resolved definition or reference location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocationHit {
    /// Repo-relative path (or decoded path when outside repo).
    pub path: String,
    /// 0-based start line.
    pub line: u32,
    /// 0-based start column.
    pub character: u32,
}

/// Concrete type text extracted from a `textDocument/hover` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoverSignature {
    /// Cleaned type or signature text suitable for code generation.
    pub text: String,
}

/// One inlay type hint returned by `textDocument/inlayHint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlayTypeHint {
    /// 0-based line index.
    pub line: u32,
    /// 0-based column index.
    pub character: u32,
    /// Cleaned label text (with leading `:` trimmed).
    pub label: String,
}

/// One call-hierarchy caller or callee symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallHierarchyHit {
    /// Symbol name.
    pub name: String,
    /// Repo-relative path.
    pub path: String,
    /// 0-based start line.
    pub line: u32,
}

/// Sends `textDocument/didOpen` for `uri`.
///
/// # Errors
///
/// Returns [`KibanError`] on write failure.
pub fn send_did_open(
    conn: &mut LspConnection,
    uri: &str,
    language_id: &str,
    source: &str,
) -> Result<(), KibanError> {
    conn.notify(
        "textDocument/didOpen",
        &json!({
            "textDocument": {
                "uri": uri,
                "languageId": language_id,
                "version": 1,
                "text": source,
            }
        }),
    )
}

/// Queries `textDocument/semanticTokens/full` and decodes delta-encoded tuples.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_semantic_tokens(
    conn: &mut LspConnection,
    uri: &str,
) -> Result<Vec<SemanticTokenHit>, KibanError> {
    let val = conn.request(
        "textDocument/semanticTokens/full",
        &json!({ "textDocument": { "uri": uri } }),
    )?;
    let Some(raw) = val.get("data").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let nums: Vec<u32> = raw
        .iter()
        .filter_map(Value::as_u64)
        .filter_map(|n| u32::try_from(n).ok())
        .collect();
    let (chunks, _) = nums.as_chunks::<5>();
    let mut out = Vec::with_capacity(chunks.len());
    let mut line = 0u32;
    let mut start_char = 0u32;
    for &[d_line, d_start, length, token_index, modifiers_bitset] in chunks {
        line = line.saturating_add(d_line);
        if d_line == 0 {
            start_char = start_char.saturating_add(d_start);
        } else {
            start_char = d_start;
        }
        out.push(SemanticTokenHit {
            line,
            start_char,
            length,
            token_index,
            modifiers_bitset,
        });
    }
    Ok(out)
}

/// Queries `textDocument/definition` at 0-based `(line, character)`.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_definition(
    conn: &mut LspConnection,
    uri: &str,
    line: u32,
    character: u32,
    repo_root: &Path,
) -> Result<Vec<LocationHit>, KibanError> {
    let val = conn.request(
        "textDocument/definition",
        &json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character }
        }),
    )?;
    Ok(decode_locations(&val, repo_root))
}

/// Queries `textDocument/hover` at 0-based `(line, character)`.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_hover(
    conn: &mut LspConnection,
    uri: &str,
    line: u32,
    character: u32,
) -> Result<Option<HoverSignature>, KibanError> {
    let val = conn.request(
        "textDocument/hover",
        &json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character }
        }),
    )?;
    let Some(contents) = val.get("contents") else {
        return Ok(None);
    };
    let raw = extract_hover_text(contents);
    let clean = clean_type_snippet(&raw);
    if clean.is_empty() {
        Ok(None)
    } else {
        Ok(Some(HoverSignature { text: clean }))
    }
}

/// Queries `textDocument/inlayHint` over `[start_line, end_line]`.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_inlay_hints(
    conn: &mut LspConnection,
    uri: &str,
    start_line: u32,
    end_line: u32,
) -> Result<Vec<InlayTypeHint>, KibanError> {
    let val = conn.request(
        "textDocument/inlayHint",
        &json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": start_line, "character": 0 },
                "end": { "line": end_line, "character": 1000 }
            }
        }),
    )?;
    let Some(arr) = val.as_array() else {
        return Ok(Vec::new());
    };
    let mut hints = Vec::with_capacity(arr.len());
    for entry in arr {
        let line = entry
            .get("position")
            .and_then(|p| p.get("line"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let character = entry
            .get("position")
            .and_then(|p| p.get("character"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let label = extract_inlay_label(entry.get("label"));
        if !label.is_empty() {
            hints.push(InlayTypeHint {
                line,
                character,
                label,
            });
        }
    }
    Ok(hints)
}

/// Queries `textDocument/references` at 0-based `(line, character)`.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_references(
    conn: &mut LspConnection,
    uri: &str,
    line: u32,
    character: u32,
    repo_root: &Path,
) -> Result<Vec<LocationHit>, KibanError> {
    let val = conn.request(
        "textDocument/references",
        &json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character },
            "context": { "includeDeclaration": false }
        }),
    )?;
    Ok(decode_locations(&val, repo_root))
}

/// Direction for call-hierarchy traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallDirection {
    /// Incoming callers (`callHierarchy/incomingCalls`).
    Incoming,
    /// Outgoing callees (`callHierarchy/outgoingCalls`).
    Outgoing,
}

/// Runs `textDocument/prepareCallHierarchy` followed by incoming or outgoing
/// calls.
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_call_hierarchy(
    conn: &mut LspConnection,
    uri: &str,
    line: u32,
    character: u32,
    direction: CallDirection,
    repo_root: &Path,
) -> Result<Vec<CallHierarchyHit>, KibanError> {
    let prepared = conn.request(
        "textDocument/prepareCallHierarchy",
        &json!({
            "textDocument": { "uri": uri },
            "position": { "line": line, "character": character }
        }),
    )?;
    let Some(first_item) = prepared.as_array().and_then(|arr| arr.first()) else {
        return Ok(Vec::new());
    };
    let (method, field) = match direction {
        CallDirection::Incoming => ("callHierarchy/incomingCalls", "from"),
        CallDirection::Outgoing => ("callHierarchy/outgoingCalls", "to"),
    };
    let calls = conn.request(method, &json!({ "item": first_item }))?;
    let Some(arr) = calls.as_array() else {
        return Ok(Vec::new());
    };
    let mut hits = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(target) = entry.get(field) else {
            continue;
        };
        let name = target
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let target_uri = target.get("uri").and_then(Value::as_str).unwrap_or("");
        let target_line = target
            .get("range")
            .and_then(|r| r.get("start"))
            .and_then(|s| s.get("line"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        if !name.is_empty() {
            hits.push(CallHierarchyHit {
                name,
                path: file_uri_to_rel_path(target_uri, repo_root),
                line: target_line,
            });
        }
    }
    Ok(hits)
}

/// Pulls `textDocument/diagnostic` entries and maps them to [`Diagnostic`].
///
/// # Errors
///
/// Returns [`KibanError`] on request timeout or protocol error.
pub fn query_pull_diagnostics(
    conn: &mut LspConnection,
    uri: &str,
    rel_path: &str,
    source: &str,
) -> Result<Vec<Diagnostic>, KibanError> {
    let encoding = conn.offset_encoding();
    let server_id = conn.server_id().to_owned();
    let val = conn.request(
        "textDocument/diagnostic",
        &json!({ "textDocument": { "uri": uri } }),
    )?;
    let Some(items) = val.get("items").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for entry in items {
        let message = entry
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if message.is_empty() {
            continue;
        }
        let severity = match entry.get("severity").and_then(Value::as_u64) {
            Some(1) => Severity::Error,
            _ => Severity::Warn,
        };
        let code = entry
            .get("code")
            .and_then(|c| {
                c.as_str()
                    .map(ToOwned::to_owned)
                    .or_else(|| c.as_i64().map(|n| n.to_string()))
            })
            .unwrap_or_else(|| "diagnostic".to_owned());
        let span = decode_span(entry.get("range"), source, encoding);
        out.push(Diagnostic {
            rule_id: format!("lsp/{server_id}/{code}"),
            path: rel_path.to_owned(),
            span,
            severity,
            message,
            note: Some(format!("source: {server_id}")),
            fix: None,
            related: Vec::new(),
        });
    }
    Ok(out)
}

fn decode_span(range: Option<&Value>, source: &str, encoding: OffsetEncoding) -> Span {
    let start_line = range
        .and_then(|r| r.get("start"))
        .and_then(|p| p.get("line"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let start_char = range
        .and_then(|r| r.get("start"))
        .and_then(|p| p.get("character"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let end_line = range
        .and_then(|r| r.get("end"))
        .and_then(|p| p.get("line"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(start_line);
    let end_char = range
        .and_then(|r| r.get("end"))
        .and_then(|p| p.get("character"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(start_char);
    let byte_start = position_to_byte_offset(source, start_line, start_char, encoding);
    let byte_end = position_to_byte_offset(source, end_line, end_char, encoding).max(byte_start);
    Span {
        line: usize::try_from(start_line).unwrap_or(0) + 1,
        column: usize::try_from(start_char).unwrap_or(0) + 1,
        end_line: usize::try_from(end_line).unwrap_or(0) + 1,
        end_column: usize::try_from(end_char).unwrap_or(0) + 1,
        byte_start,
        byte_end,
    }
}

fn decode_locations(val: &Value, repo_root: &Path) -> Vec<LocationHit> {
    let mut hits = Vec::new();
    if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(hit) = decode_one_location(item, repo_root) {
                hits.push(hit);
            }
        }
    } else if let Some(hit) = decode_one_location(val, repo_root) {
        hits.push(hit);
    }
    hits
}

fn decode_one_location(val: &Value, repo_root: &Path) -> Option<LocationHit> {
    let uri = val
        .get("uri")
        .or_else(|| val.get("targetUri"))
        .and_then(Value::as_str)?;
    let range = val.get("range").or_else(|| val.get("targetRange"))?;
    let line = range
        .get("start")
        .and_then(|s| s.get("line"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    let character = range
        .get("start")
        .and_then(|s| s.get("character"))
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    Some(LocationHit {
        path: file_uri_to_rel_path(uri, repo_root),
        line,
        character,
    })
}

fn extract_hover_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Object(map) => map
            .get("value")
            .and_then(Value::as_str)
            .map_or_default(str::to_owned),
        Value::Array(arr) => arr
            .iter()
            .map(extract_hover_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null | Value::Bool(_) | Value::Number(_) => String::new(),
    }
}

fn clean_type_snippet(raw: &str) -> String {
    let mut lines = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !trimmed.is_empty() && (in_fence || !raw.contains("```")) {
            lines.push(trimmed);
        }
    }
    lines.first().copied().unwrap_or("").to_owned()
}

fn extract_inlay_label(label: Option<&Value>) -> String {
    let Some(val) = label else {
        return String::new();
    };
    let raw = val.as_str().map_or_else(
        || {
            val.as_array().map_or_else(String::new, |parts| {
                parts
                    .iter()
                    .filter_map(|p| p.get("value").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
        },
        ToOwned::to_owned,
    );
    raw.trim().trim_start_matches(':').trim().to_owned()
}
