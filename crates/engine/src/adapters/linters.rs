//! External structured-JSON linter adapters (`typos`, `rumdl`, `hakkiri`,
//! `shellcheck`, `arbitre`).

use std::{
    path::Path,
    process::{Command, Stdio},
};

use kiban_core::{
    diagnostic::{Diagnostic, TextEdit},
    plan::Severity,
};
use serde::Deserialize;

use super::run::{StagedBuffer, line_offset_span, point_span, run_stdin};
use crate::checks::text_edit_for_span;

#[derive(Deserialize)]
struct TyposEvent {
    #[serde(rename = "type")]
    event: String,
    line_num: Option<usize>,
    byte_offset: Option<usize>,
    typo: Option<String>,
    #[serde(default)]
    corrections: Vec<String>,
}

#[derive(Deserialize)]
struct RumdlFixRange {
    start: usize,
    end: usize,
}

#[derive(Deserialize)]
struct RumdlFix {
    range: RumdlFixRange,
    replacement: String,
}

#[derive(Deserialize)]
struct RumdlAlert {
    line: usize,
    column: usize,
    rule: String,
    message: String,
    severity: Option<String>,
    fix: Option<RumdlFix>,
}

#[derive(Deserialize)]
struct HakkiriAlert {
    line: usize,
    column: usize,
    end_line: Option<usize>,
    end_column: Option<usize>,
    level: Option<String>,
    rule: String,
    message: String,
}

#[derive(Deserialize)]
struct HakkiriReport {
    #[serde(default)]
    alerts: Vec<HakkiriAlert>,
}

#[derive(Deserialize)]
struct ShellcheckComment {
    line: usize,
    #[serde(rename = "endLine")]
    end_line: Option<usize>,
    column: usize,
    #[serde(rename = "endColumn")]
    end_column: Option<usize>,
    level: String,
    code: u64,
    message: String,
}

#[derive(Deserialize)]
struct ArbitreEdit {
    start: usize,
    end: usize,
    new_text: String,
}

#[derive(Deserialize)]
struct ArbitreFix {
    #[serde(default)]
    edits: Vec<ArbitreEdit>,
}

#[derive(Deserialize)]
struct ArbitreFinding {
    line: usize,
    column: usize,
    end_line: Option<usize>,
    end_column: Option<usize>,
    id: Option<String>,
    #[serde(rename = "kind")]
    category: Option<String>,
    severity: Option<String>,
    message: String,
    fix: Option<ArbitreFix>,
}

pub(super) fn run_typos(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let mut args = vec![
        "--isolated".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
    ];
    if let Some(cfg) = config_path {
        args.push("--config".to_owned());
        args.push(cfg.display().to_string());
    }
    args.push("-".to_owned());

    let Some(output) = run_stdin(repo_root, bin, &args, source) else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();

    for line in stdout.lines() {
        let Ok(ev) = serde_json::from_str::<TyposEvent>(line) else {
            continue;
        };
        if ev.event != "typo" {
            continue;
        }
        let (Some(line_num), Some(byte_offset), Some(typo)) =
            (ev.line_num, ev.byte_offset, ev.typo)
        else {
            continue;
        };
        let span = line_offset_span(source, line_num, byte_offset, typo.len());
        let suggestion = if ev.corrections.is_empty() {
            String::new()
        } else {
            format!("; should be {}", ev.corrections.join(" or "))
        };
        let fix = match ev.corrections.as_slice() {
            [replacement] => Some(text_edit_for_span(span, replacement.clone())),
            _ => None,
        };
        out.push(Diagnostic {
            rule_id: "typos/spelling".to_owned(),
            path: rel_path.to_owned(),
            span,
            severity: Severity::Error,
            message: format!("`{typo}` is a typo{suggestion}"),
            note: None,
            fix,
            related: Vec::new(),
            rich_message: None,
            rich_note: None,
        });
    }
    out
}

pub(super) fn run_rumdl_check(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let mut args = vec!["--isolated".to_owned()];
    if let Some(cfg) = config_path {
        args.push("--config".to_owned());
        args.push(cfg.display().to_string());
    }
    args.extend([
        "check".to_owned(),
        "--output-format".to_owned(),
        "json".to_owned(),
        "--stdin".to_owned(),
    ]);

    let Some(alerts) = run_stdin(repo_root, bin, &args, source)
        .and_then(|output| serde_json::from_slice::<Vec<RumdlAlert>>(&output.stdout).ok())
    else {
        return Vec::new();
    };
    alerts
        .into_iter()
        .map(|alert| {
            let severity = match alert.severity.as_deref() {
                Some("warning" | "warn" | "info") => Severity::Warn,
                _ => Severity::Error,
            };
            let span = point_span(source, alert.line, alert.column, alert.line, alert.column);
            let fix = alert.fix.map(|edit| TextEdit {
                byte_start: edit.range.start.min(source.len()),
                byte_end: edit.range.end.min(source.len()),
                replacement: edit.replacement,
            });
            Diagnostic {
                rule_id: format!("rumdl/{}", alert.rule),
                path: rel_path.to_owned(),
                span,
                severity,
                message: alert.message,
                note: None,
                fix,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }
        })
        .collect()
}

pub(super) fn run_hakkiri(
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let Some(report) = config_path
        .and_then(|cfg| StagedBuffer::create(cfg, rel_path, source))
        .and_then(|stage| {
            Command::new(bin)
                .current_dir(stage.temp_dir.path())
                .args([
                    "check",
                    "--config",
                    &stage.config.display().to_string(),
                    "--format",
                    "json",
                    &stage.file.display().to_string(),
                ])
                .stdin(Stdio::null())
                .output()
                .ok()
        })
        .and_then(|output| serde_json::from_slice::<HakkiriReport>(&output.stdout).ok())
    else {
        return Vec::new();
    };
    report
        .alerts
        .into_iter()
        .map(|alert| {
            let severity = match alert.level.as_deref() {
                Some("error") => Severity::Error,
                _ => Severity::Warn,
            };
            let span = point_span(
                source,
                alert.line,
                alert.column,
                alert.end_line.unwrap_or(alert.line),
                alert.end_column.unwrap_or(alert.column),
            );
            Diagnostic {
                rule_id: format!("hakkiri/{}", alert.rule),
                path: rel_path.to_owned(),
                span,
                severity,
                message: alert.message,
                note: None,
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }
        })
        .collect()
}

pub(super) fn run_shellcheck(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let mut args = vec!["--format=json".to_owned()];
    if let Some(cfg) = config_path {
        args.push(format!("--rcfile={}", cfg.display()));
    } else {
        args.push("--norc".to_owned());
    }
    args.push("-".to_owned());

    let Some(comments) = run_stdin(repo_root, bin, &args, source)
        .and_then(|output| serde_json::from_slice::<Vec<ShellcheckComment>>(&output.stdout).ok())
    else {
        return Vec::new();
    };
    comments
        .into_iter()
        .map(|item| {
            let severity = match item.level.as_str() {
                "error" => Severity::Error,
                _ => Severity::Warn,
            };
            let span = point_span(
                source,
                item.line,
                item.column,
                item.end_line.unwrap_or(item.line),
                item.end_column.unwrap_or(item.column),
            );
            Diagnostic {
                rule_id: format!("shellcheck/SC{}", item.code),
                path: rel_path.to_owned(),
                span,
                severity,
                message: item.message,
                note: None,
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }
        })
        .collect()
}

pub(super) fn run_arbitre(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let mut args = vec![
        "--format".to_owned(),
        "json".to_owned(),
        format!("--stdin-filename={rel_path}"),
    ];
    if let Some(cfg) = config_path {
        args.push(format!("--config-file={}", cfg.display()));
    }
    args.push("-".to_owned());

    let Some(findings) = run_stdin(repo_root, bin, &args, source)
        .and_then(|output| serde_json::from_slice::<Vec<ArbitreFinding>>(&output.stdout).ok())
    else {
        return Vec::new();
    };
    findings
        .into_iter()
        .map(|item| {
            let severity = match item.severity.as_deref() {
                Some("warn" | "warning" | "info") => Severity::Warn,
                _ => Severity::Error,
            };
            let suffix = item
                .id
                .or(item.category)
                .unwrap_or_else(|| "lint".to_owned());
            let span = point_span(
                source,
                item.line,
                item.column,
                item.end_line.unwrap_or(item.line),
                item.end_column.unwrap_or(item.column),
            );
            let fix = item.fix.and_then(|fix| match fix.edits.as_slice() {
                [edit] => Some(TextEdit {
                    byte_start: edit.start.min(source.len()),
                    byte_end: edit.end.min(source.len()),
                    replacement: edit.new_text.clone(),
                }),
                _ => None,
            });
            Diagnostic {
                rule_id: format!("arbitre/{suffix}"),
                path: rel_path.to_owned(),
                span,
                severity,
                message: item.message,
                note: None,
                fix,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            }
        })
        .collect()
}
