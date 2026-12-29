//! Readers for `cargo`, `tsc`, `go`, `pyright`, `ruff`, `swiftc`, and
//! `custom` compiler JSON diagnostic logs.

mod presets;

use std::{collections::BTreeMap, fs, path::Path};

use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation, Span},
    error::KibanError,
    plan::{CompilerJsonFormat, CompilerJsonMapping, CompilerJsonSpec, Severity},
};
use serde_json::{Map, Value};

use self::presets::{parse_pyright_record, parse_ruff_record, parse_swiftc_record};

/// Reads a compiler JSON file for `spec` under `max_bytes`.
///
/// Accepts JSON arrays, single JSON objects (such as `go vet -json`), and
/// line-delimited JSON (such as `cargo check --message-format=json` and
/// `go build -json`).
///
/// # Errors
///
/// Returns [`KibanError::OutOfRange`] when the file exceeds `max_bytes`,
/// [`KibanError::Io`] on read errors, or [`KibanError::Parse`] on malformed
/// JSON.
pub fn read_compiler_json_file(
    repo_root: &Path,
    path: &Path,
    spec: &CompilerJsonSpec,
    max_bytes: u64,
) -> Result<Vec<Diagnostic>, KibanError> {
    spec.validate()?;
    let meta = fs::metadata(path).map_err(|err| KibanError::io(path, err))?;
    if meta.len() > max_bytes {
        return Err(KibanError::out_of_range(
            format!("artifact `{}` size", path.display()),
            meta.len(),
            format!("exceeds max_artifact_bytes cap ({max_bytes})"),
        ));
    }
    let raw = fs::read_to_string(path).map_err(|err| KibanError::io(path, err))?;
    parse_compiler_json_str(repo_root, &raw, spec)
}

/// Parses compiler JSON text from memory according to `spec`.
///
/// # Errors
///
/// Returns [`KibanError::Parse`] when the text is neither valid JSON nor valid
/// line-delimited JSON.
pub fn parse_compiler_json_str(
    repo_root: &Path,
    raw: &str,
    spec: &CompilerJsonSpec,
) -> Result<Vec<Diagnostic>, KibanError> {
    let records = decode_json_records(raw, spec.format)?;
    let mut diagnostics = Vec::new();
    for record in &records {
        match spec.format {
            CompilerJsonFormat::Cargo => {
                if let Some(diag) = parse_cargo_record(repo_root, record, &spec.severity_map) {
                    diagnostics.push(diag);
                }
            }
            CompilerJsonFormat::Tsc => {
                if let Some(diag) = parse_tsc_record(repo_root, record, &spec.severity_map) {
                    diagnostics.push(diag);
                }
            }
            CompilerJsonFormat::Go => {
                parse_go_record(repo_root, record, &spec.severity_map, &mut diagnostics);
            }
            CompilerJsonFormat::Pyright => {
                parse_pyright_record(repo_root, record, &spec.severity_map, &mut diagnostics);
            }
            CompilerJsonFormat::Ruff => {
                if let Some(diag) = parse_ruff_record(repo_root, record, &spec.severity_map) {
                    diagnostics.push(diag);
                }
            }
            CompilerJsonFormat::Swiftc => {
                if let Some(diag) = parse_swiftc_record(repo_root, record, &spec.severity_map) {
                    diagnostics.push(diag);
                }
            }
            CompilerJsonFormat::Custom => {
                if let Some(mapping) = &spec.mapping
                    && let Some(diag) =
                        parse_custom_record(repo_root, record, mapping, &spec.severity_map)
                {
                    diagnostics.push(diag);
                }
            }
        }
    }
    Ok(diagnostics)
}

fn decode_json_records(raw: &str, format: CompilerJsonFormat) -> Result<Vec<Value>, KibanError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Array(items)) => Ok(items),
        Ok(
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)),
        ) => Ok(vec![other]),
        Err(_) => trimmed
            .lines()
            .enumerate()
            .filter_map(|(idx, line)| {
                let entry = line.trim();
                (!entry.is_empty()).then_some((idx, entry))
            })
            .map(|(idx, entry)| {
                serde_json::from_str::<Value>(entry).map_err(|err| {
                    KibanError::parse(
                        format!("{} compiler JSON line {}", format.as_str(), idx + 1),
                        err,
                    )
                })
            })
            .collect(),
    }
}

fn parse_cargo_record(
    repo_root: &Path,
    record: &Value,
    severity_map: &BTreeMap<String, Severity>,
) -> Option<Diagnostic> {
    if let Some(reason) = record.get("reason").and_then(Value::as_str)
        && reason != "compiler-message"
    {
        return None;
    }
    let msg_obj = record
        .get("message")
        .filter(|v| v.is_object())
        .unwrap_or(record);
    let level = msg_obj.get("level").and_then(Value::as_str)?;
    let severity = resolve_severity(level, severity_map, default_cargo_severity)?;
    let text = msg_obj.get("message").and_then(Value::as_str)?;
    let spans = msg_obj.get("spans").and_then(Value::as_array)?;
    let primary = spans
        .iter()
        .find(|s| s.get("is_primary").and_then(Value::as_bool) == Some(true))
        .or_else(|| spans.first())?;

    let rel_path =
        normalize_diag_path(repo_root, primary.get("file_name").and_then(Value::as_str)?);
    let span = extract_cargo_span(primary);
    let code = msg_obj
        .pointer("/code/code")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty());
    let rule_id = code.map_or_else(
        || "compiler/cargo/diagnostic".to_owned(),
        |c| format!("compiler/cargo/{c}"),
    );

    let related: Vec<RelatedLocation> = spans
        .iter()
        .filter(|s| s.get("is_primary").and_then(Value::as_bool) != Some(true))
        .filter_map(|s| {
            let file = s.get("file_name").and_then(Value::as_str)?;
            let label = s
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("related span");
            Some(RelatedLocation {
                path: normalize_diag_path(repo_root, file),
                span: extract_cargo_span(s),
                message: label.to_owned(),
            })
        })
        .collect();

    let note = msg_obj
        .get("children")
        .and_then(Value::as_array)
        .map(|children| {
            children
                .iter()
                .filter_map(|c| c.get("message").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|joined| !joined.is_empty());

    Some(Diagnostic {
        rule_id,
        path: rel_path,
        span,
        severity,
        message: text.to_owned(),
        note,
        fix: None,
        related,
        rich_message: None,
        rich_note: None,
    })
}

fn extract_cargo_span(span_obj: &Value) -> Span {
    let line = json_usize(span_obj.get("line_start")).unwrap_or(1).max(1);
    let column = json_usize(span_obj.get("column_start")).unwrap_or(1).max(1);
    let end_line = json_usize(span_obj.get("line_end"))
        .unwrap_or(line)
        .max(line);
    let end_column = json_usize(span_obj.get("column_end"))
        .unwrap_or(column)
        .max(1);
    Span {
        line,
        column,
        end_line,
        end_column,
        byte_start: json_usize(span_obj.get("byte_start")).unwrap_or(0),
        byte_end: json_usize(span_obj.get("byte_end")).unwrap_or(0),
    }
}

fn parse_tsc_record(
    repo_root: &Path,
    record: &Value,
    severity_map: &BTreeMap<String, Severity>,
) -> Option<Diagnostic> {
    let raw_path = record
        .get("file")
        .or_else(|| record.get("path"))
        .or_else(|| record.get("fileName"))
        .and_then(Value::as_str)?;
    let message = extract_tsc_message(record)?;
    let raw_sev = record
        .get("category")
        .or_else(|| record.get("severity"))
        .and_then(Value::as_str)
        .unwrap_or("error");
    let severity = resolve_severity(raw_sev, severity_map, default_tsc_severity)?;

    let line = json_usize(record.get("line")).unwrap_or(1).max(1);
    let column = json_usize(record.get("column").or_else(|| record.get("col")))
        .unwrap_or(1)
        .max(1);
    let end_line = json_usize(record.get("endLine").or_else(|| record.get("end_line")))
        .unwrap_or(line)
        .max(line);
    let end_column = json_usize(record.get("endColumn").or_else(|| record.get("end_column")))
        .unwrap_or(column)
        .max(1);

    let rule_id = match record.get("code").and_then(json_code_string) {
        Some(code) if code.starts_with("TS") => format!("compiler/tsc/{code}"),
        Some(code) => format!("compiler/tsc/TS{code}"),
        None => "compiler/tsc/diagnostic".to_owned(),
    };

    Some(Diagnostic {
        rule_id,
        path: normalize_diag_path(repo_root, raw_path),
        span: Span {
            line,
            column,
            end_line,
            end_column,
            byte_start: 0,
            byte_end: 0,
        },
        severity,
        message,
        note: None,
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    })
}

fn extract_tsc_message(record: &Value) -> Option<String> {
    if let Some(msg) = record.get("message").and_then(Value::as_str) {
        return Some(msg.to_owned());
    }
    match record.get("messageText")? {
        Value::String(s) => Some(s.clone()),
        Value::Object(obj) => obj
            .get("messageText")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
    }
}

fn parse_go_record(
    repo_root: &Path,
    record: &Value,
    severity_map: &BTreeMap<String, Severity>,
    out: &mut Vec<Diagnostic>,
) {
    let flat_pair = record
        .get("file")
        .or_else(|| record.get("path"))
        .and_then(Value::as_str)
        .zip(record.get("message").and_then(Value::as_str));
    match (record.get("Output").and_then(Value::as_str), flat_pair) {
        (Some(output), _) => parse_go_build_output(repo_root, output, severity_map, out),
        (None, Some((raw_path, msg))) => {
            parse_go_flat_record(repo_root, record, raw_path, msg, severity_map, out);
        }
        (None, None) => {
            if let Some(pkg_map) = record.as_object() {
                parse_go_vet_map(repo_root, pkg_map, severity_map, out);
            }
        }
    }
}

fn parse_go_build_output(
    repo_root: &Path,
    output: &str,
    severity_map: &BTreeMap<String, Severity>,
    out: &mut Vec<Diagnostic>,
) {
    let Some(sev) = resolve_severity("error", severity_map, default_go_build_severity) else {
        return;
    };
    for line in output.lines() {
        if let Some((file, line_no, col_no, msg)) = parse_go_pos_line(line) {
            out.push(Diagnostic {
                rule_id: "compiler/go/build".to_owned(),
                path: normalize_diag_path(repo_root, file),
                span: point_span(line_no, col_no),
                severity: sev,
                message: msg.to_owned(),
                note: None,
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }
}

fn parse_go_flat_record(
    repo_root: &Path,
    record: &Value,
    raw_path: &str,
    msg: &str,
    severity_map: &BTreeMap<String, Severity>,
    out: &mut Vec<Diagnostic>,
) {
    let raw_sev = record
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("warning");
    let Some(sev) = resolve_severity(raw_sev, severity_map, default_go_vet_severity) else {
        return;
    };
    let line = json_usize(record.get("line")).unwrap_or(1).max(1);
    let col = json_usize(record.get("column").or_else(|| record.get("col")))
        .unwrap_or(1)
        .max(1);
    let rule_id = record
        .get("code")
        .or_else(|| record.get("analyzer"))
        .and_then(json_code_string)
        .map_or_else(
            || "compiler/go/diagnostic".to_owned(),
            |code| format!("compiler/go/{code}"),
        );
    out.push(Diagnostic {
        rule_id,
        path: normalize_diag_path(repo_root, raw_path),
        span: point_span(line, col),
        severity: sev,
        message: msg.to_owned(),
        note: None,
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    });
}

fn parse_go_vet_map(
    repo_root: &Path,
    pkg_map: &Map<String, Value>,
    severity_map: &BTreeMap<String, Severity>,
    out: &mut Vec<Diagnostic>,
) {
    let Some(sev) = resolve_severity("warning", severity_map, default_go_vet_severity) else {
        return;
    };
    for analyzers_val in pkg_map.values() {
        let Some(analyzers) = analyzers_val.as_object() else {
            continue;
        };
        for (analyzer, entries_val) in analyzers {
            let Some(entries) = entries_val.as_array() else {
                continue;
            };
            for item in entries {
                if let (Some(posn), Some(msg)) = (
                    item.get("posn").and_then(Value::as_str),
                    item.get("message").and_then(Value::as_str),
                ) && let Some((file, line_no, col_no)) = parse_go_posn(posn)
                {
                    out.push(Diagnostic {
                        rule_id: format!("compiler/go/{analyzer}"),
                        path: normalize_diag_path(repo_root, file),
                        span: point_span(line_no, col_no),
                        severity: sev,
                        message: msg.to_owned(),
                        note: None,
                        fix: None,
                        related: Vec::new(),
                        rich_message: None,
                        rich_note: None,
                    });
                }
            }
        }
    }
}

fn parse_custom_record(
    repo_root: &Path,
    record: &Value,
    mapping: &CompilerJsonMapping,
    severity_map: &BTreeMap<String, Severity>,
) -> Option<Diagnostic> {
    let raw_path = record.pointer(&mapping.path)?.as_str()?;
    let message = record.pointer(&mapping.message)?.as_str()?;
    let line = mapping
        .line
        .as_deref()
        .and_then(|ptr| record.pointer(ptr))
        .and_then(json_usize_val)
        .unwrap_or(1)
        .max(1);
    let col = mapping
        .col
        .as_deref()
        .and_then(|ptr| record.pointer(ptr))
        .and_then(json_usize_val)
        .unwrap_or(1)
        .max(1);
    let rule_id = mapping
        .code
        .as_deref()
        .and_then(|ptr| record.pointer(ptr))
        .and_then(json_code_string)
        .map_or_else(
            || "compiler/custom/diagnostic".to_owned(),
            |code| format!("compiler/custom/{code}"),
        );
    let raw_sev = mapping
        .severity
        .as_deref()
        .and_then(|ptr| record.pointer(ptr))
        .and_then(Value::as_str)
        .unwrap_or("error");
    let severity = resolve_severity(raw_sev, severity_map, default_custom_severity)?;

    Some(Diagnostic {
        rule_id,
        path: normalize_diag_path(repo_root, raw_path),
        span: point_span(line, col),
        severity,
        message: message.to_owned(),
        note: None,
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    })
}

pub(super) fn resolve_severity(
    raw: &str,
    severity_map: &BTreeMap<String, Severity>,
    default_fn: fn(&str) -> Option<Severity>,
) -> Option<Severity> {
    let lower = raw.trim().to_ascii_lowercase();
    let mapped = severity_map
        .get(raw)
        .or_else(|| severity_map.get(&lower))
        .copied()
        .or_else(|| default_fn(&lower))?;
    (mapped != Severity::Off).then_some(mapped)
}

fn default_cargo_severity(lower: &str) -> Option<Severity> {
    match lower {
        "error" | "failure-note" | "ice" => Some(Severity::Error),
        "warning" | "warn" => Some(Severity::Warn),
        _ => None,
    }
}

fn default_tsc_severity(lower: &str) -> Option<Severity> {
    match lower {
        "error" => Some(Severity::Error),
        "warning" | "warn" | "suggestion" | "message" => Some(Severity::Warn),
        _ => None,
    }
}

fn default_go_build_severity(lower: &str) -> Option<Severity> {
    match lower {
        "warning" | "warn" => Some(Severity::Warn),
        "off" | "ignore" => None,
        _ => Some(Severity::Error),
    }
}

fn default_go_vet_severity(lower: &str) -> Option<Severity> {
    match lower {
        "error" => Some(Severity::Error),
        "off" | "ignore" => None,
        _ => Some(Severity::Warn),
    }
}

fn default_custom_severity(lower: &str) -> Option<Severity> {
    match lower {
        "warn" | "warning" | "info" | "note" => Some(Severity::Warn),
        "off" | "ignore" | "none" => None,
        _ => Some(Severity::Error),
    }
}

fn parse_go_pos_line(line: &str) -> Option<(&str, usize, usize, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (prefix, msg) = trimmed.split_once(": ")?;
    let (file, line_no, col_no) = parse_go_posn(prefix)?;
    Some((file, line_no, col_no, msg.trim()))
}

fn parse_go_posn(posn: &str) -> Option<(&str, usize, usize)> {
    let (before_last, last) = posn.rsplit_once(':')?;
    let last_num = last.parse::<usize>().ok()?;
    if let Some((file, prev)) = before_last.rsplit_once(':')
        && let Ok(line_num) = prev.parse::<usize>()
    {
        return Some((file, line_num.max(1), last_num.max(1)));
    }
    Some((before_last, last_num.max(1), 1))
}

pub(super) fn normalize_diag_path(repo_root: &Path, raw: &str) -> String {
    let candidate = Path::new(raw);
    let stripped = if candidate.is_absolute() {
        candidate
            .strip_prefix(repo_root)
            .or_else(|_| {
                repo_root
                    .canonicalize()
                    .ok()
                    .and_then(|canon| candidate.strip_prefix(canon).ok())
                    .ok_or(())
            })
            .unwrap_or(candidate)
            .to_string_lossy()
            .into_owned()
    } else {
        raw.to_owned()
    };
    stripped
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_owned()
}

pub(super) fn json_usize(opt: Option<&Value>) -> Option<usize> {
    opt.and_then(json_usize_val)
}

fn json_usize_val(val: &Value) -> Option<usize> {
    match val {
        Value::Number(num) => num.as_u64().and_then(|n| usize::try_from(n).ok()),
        Value::String(s) => s.trim().parse::<usize>().ok(),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

pub(super) fn json_code_string(val: &Value) -> Option<String> {
    match val {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Null | Value::Bool(_) | Value::String(_) | Value::Array(_) | Value::Object(_) => {
            None
        }
    }
}

const fn point_span(line: usize, column: usize) -> Span {
    Span {
        line,
        column,
        end_line: line,
        end_column: column,
        byte_start: 0,
        byte_end: 0,
    }
}
