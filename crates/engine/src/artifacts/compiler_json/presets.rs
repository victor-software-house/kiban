//! Preset parsers for `pyright`, `ruff`, and `swiftc` compiler JSON logs.

use std::{collections::BTreeMap, path::Path};

use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::Severity,
};
use serde_json::Value;

use super::{json_code_string, json_usize, normalize_diag_path, resolve_severity};

pub(super) fn parse_pyright_record(
    repo_root: &Path,
    record: &Value,
    severity_map: &BTreeMap<String, Severity>,
    out: &mut Vec<Diagnostic>,
) {
    if let Some(items) = record.get("generalDiagnostics").and_then(Value::as_array) {
        for item in items {
            if let Some(diag) = parse_pyright_entry(repo_root, item, severity_map) {
                out.push(diag);
            }
        }
        return;
    }
    if let Some(diag) = parse_pyright_entry(repo_root, record, severity_map) {
        out.push(diag);
    }
}

fn parse_pyright_entry(
    repo_root: &Path,
    entry: &Value,
    severity_map: &BTreeMap<String, Severity>,
) -> Option<Diagnostic> {
    let raw_path = entry
        .get("file")
        .or_else(|| entry.get("path"))
        .and_then(Value::as_str)?;
    let message = entry.get("message").and_then(Value::as_str)?;
    let raw_sev = entry
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("error");
    let severity = resolve_severity(raw_sev, severity_map, default_pyright_severity)?;
    let span = extract_zero_based_range(entry.get("range"));
    let rule_id = entry
        .get("rule")
        .or_else(|| entry.get("code"))
        .and_then(json_code_string)
        .map_or_else(
            || "compiler/pyright/diagnostic".to_owned(),
            |code| format!("compiler/pyright/{code}"),
        );

    Some(
        Diagnostic::builder()
            .rule_id(rule_id)
            .path(normalize_diag_path(repo_root, raw_path))
            .span(span)
            .severity(severity)
            .message(message)
            .build(),
    )
}

pub(super) fn parse_ruff_record(
    repo_root: &Path,
    record: &Value,
    severity_map: &BTreeMap<String, Severity>,
) -> Option<Diagnostic> {
    let raw_path = record
        .get("filename")
        .or_else(|| record.get("file"))
        .and_then(Value::as_str)?;
    let message = record.get("message").and_then(Value::as_str)?;
    let raw_sev = record
        .get("severity")
        .and_then(Value::as_str)
        .unwrap_or("error");
    let severity = resolve_severity(raw_sev, severity_map, default_ruff_severity)?;

    let loc = record.get("location");
    let end_loc = record.get("end_location");
    let line = json_usize(loc.and_then(|l| l.get("row")))
        .unwrap_or(1)
        .max(1);
    let column = json_usize(loc.and_then(|l| l.get("column")))
        .unwrap_or(1)
        .max(1);
    let end_line = json_usize(end_loc.and_then(|l| l.get("row")))
        .unwrap_or(line)
        .max(line);
    let end_column = json_usize(end_loc.and_then(|l| l.get("column")))
        .unwrap_or(column)
        .max(1);

    let rule_id = record.get("code").and_then(json_code_string).map_or_else(
        || "compiler/ruff/diagnostic".to_owned(),
        |code| format!("compiler/ruff/{code}"),
    );

    Some(
        Diagnostic::builder()
            .rule_id(rule_id)
            .path(normalize_diag_path(repo_root, raw_path))
            .span(Span {
                line,
                column,
                end_line,
                end_column,
                byte_start: 0,
                byte_end: 0,
            })
            .severity(severity)
            .message(message)
            .build(),
    )
}

pub(super) fn parse_swiftc_record(
    repo_root: &Path,
    record: &Value,
    severity_map: &BTreeMap<String, Severity>,
) -> Option<Diagnostic> {
    let raw_path = record
        .get("file")
        .or_else(|| record.get("filename"))
        .or_else(|| record.get("path"))
        .and_then(Value::as_str)?;
    let message = record
        .get("message")
        .or_else(|| record.get("text"))
        .and_then(Value::as_str)?;
    let raw_sev = record
        .get("severity")
        .or_else(|| record.get("level"))
        .or_else(|| record.get("category"))
        .and_then(Value::as_str)
        .unwrap_or("error");
    let severity = resolve_severity(raw_sev, severity_map, default_swiftc_severity)?;

    let line = json_usize(record.get("line")).unwrap_or(1).max(1);
    let column = json_usize(record.get("column").or_else(|| record.get("col")))
        .unwrap_or(1)
        .max(1);
    let end_line = json_usize(record.get("end_line").or_else(|| record.get("endLine")))
        .unwrap_or(line)
        .max(line);
    let end_column = json_usize(record.get("end_column").or_else(|| record.get("endColumn")))
        .unwrap_or(column)
        .max(1);

    let rule_id = record
        .get("code")
        .or_else(|| record.get("categoryName"))
        .or_else(|| record.get("diagnostic_id"))
        .and_then(json_code_string)
        .map_or_else(
            || "compiler/swiftc/diagnostic".to_owned(),
            |code| format!("compiler/swiftc/{code}"),
        );

    Some(
        Diagnostic::builder()
            .rule_id(rule_id)
            .path(normalize_diag_path(repo_root, raw_path))
            .span(Span {
                line,
                column,
                end_line,
                end_column,
                byte_start: 0,
                byte_end: 0,
            })
            .severity(severity)
            .message(message)
            .build(),
    )
}

fn extract_zero_based_range(range: Option<&Value>) -> Span {
    let start = range.and_then(|r| r.get("start"));
    let end = range.and_then(|r| r.get("end"));
    let line = json_usize(start.and_then(|s| s.get("line"))).map_or(1, |n| n.saturating_add(1));
    let column =
        json_usize(start.and_then(|s| s.get("character"))).map_or(1, |n| n.saturating_add(1));
    let end_line = json_usize(end.and_then(|e| e.get("line")))
        .map_or(line, |n| n.saturating_add(1))
        .max(line);
    let end_column = json_usize(end.and_then(|e| e.get("character")))
        .map_or(column, |n| n.saturating_add(1))
        .max(1);
    Span {
        line,
        column,
        end_line,
        end_column,
        byte_start: 0,
        byte_end: 0,
    }
}

fn default_pyright_severity(lower: &str) -> Option<Severity> {
    match lower {
        "error" => Some(Severity::Error),
        "warning" | "warn" | "information" | "info" => Some(Severity::Warn),
        _ => None,
    }
}

fn default_ruff_severity(lower: &str) -> Option<Severity> {
    match lower {
        "warning" | "warn" | "info" => Some(Severity::Warn),
        "off" | "ignore" => None,
        _ => Some(Severity::Error),
    }
}

fn default_swiftc_severity(lower: &str) -> Option<Severity> {
    match lower {
        "error" | "fatal" => Some(Severity::Error),
        "warning" | "warn" | "remark" => Some(Severity::Warn),
        _ => None,
    }
}
