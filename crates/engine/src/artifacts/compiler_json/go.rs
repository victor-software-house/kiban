//! Go build and vet JSON log readers.

use std::{collections::BTreeMap, path::Path};

use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use serde_json::{Map, Value};

use super::{json_code_string, json_usize, normalize_diag_path, point_span, resolve_severity};

pub(super) fn parse_go_record(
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
