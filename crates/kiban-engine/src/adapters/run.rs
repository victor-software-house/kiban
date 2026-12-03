//! Runs Tier 3 `--config` tools and parses their output.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use std::{fs, thread};

use kiban_core::diagnostic::{Diagnostic, Span, TextEdit};
use kiban_core::plan::Severity;
use serde::Deserialize;
use tempfile::{Builder, TempDir};

const ADAPTER_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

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
struct JactionlintEdit {
    start: usize,
    end: usize,
    new_text: String,
}

#[derive(Deserialize)]
struct JactionlintFix {
    #[serde(default)]
    edits: Vec<JactionlintEdit>,
}

#[derive(Deserialize)]
struct JactionlintFinding {
    line: usize,
    column: usize,
    end_line: Option<usize>,
    end_column: Option<usize>,
    id: Option<String>,
    #[serde(rename = "kind")]
    category: Option<String>,
    severity: Option<String>,
    message: String,
    fix: Option<JactionlintFix>,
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
        let fix = (ev.corrections.len() == 1).then(|| TextEdit {
            byte_start: span.byte_start,
            byte_end: span.byte_end,
            replacement: ev.corrections[0].clone(),
        });
        out.push(Diagnostic {
            rule_id: "typos/spelling".to_owned(),
            path: rel_path.to_owned(),
            span,
            severity: Severity::Error,
            message: format!("`{typo}` is a typo{suggestion}"),
            note: None,
            fix,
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

    let Some(output) = run_stdin(repo_root, bin, &args, source) else {
        return Vec::new();
    };
    let Ok(alerts) = serde_json::from_slice::<Vec<RumdlAlert>>(&output.stdout) else {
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
            }
        })
        .collect()
}

pub(super) fn format_rumdl(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    source: &str,
) -> Option<String> {
    let mut args = vec!["--isolated".to_owned()];
    if let Some(cfg) = config_path {
        args.push("--config".to_owned());
        args.push(cfg.display().to_string());
    }
    args.extend(["fmt".to_owned(), "-".to_owned()]);
    run_formatter(repo_root, bin, &args, source)
}

pub(super) fn run_hakkiri(
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let Some(cfg) = config_path else {
        return Vec::new();
    };
    let Some(stage) = StagedBuffer::create(cfg, rel_path, source) else {
        return Vec::new();
    };
    let output = Command::new(bin)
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
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    let Ok(report) = serde_json::from_slice::<HakkiriReport>(&output.stdout) else {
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

    let Some(output) = run_stdin(repo_root, bin, &args, source) else {
        return Vec::new();
    };
    let Ok(comments) = serde_json::from_slice::<Vec<ShellcheckComment>>(&output.stdout) else {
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
            }
        })
        .collect()
}

pub(super) fn format_shfmt(
    repo_root: &Path,
    bin: &str,
    rel_path: &str,
    extra_args: &[String],
    source: &str,
) -> Option<String> {
    let mut args = extra_args.to_vec();
    args.push("--filename".to_owned());
    args.push(rel_path.to_owned());
    run_formatter(repo_root, bin, &args, source)
}

pub(super) fn run_shfmt_check(
    repo_root: &Path,
    bin: &str,
    rel_path: &str,
    extra_args: &[String],
    source: &str,
) -> Vec<Diagnostic> {
    let Some(formatted) = format_shfmt(repo_root, bin, rel_path, extra_args, source) else {
        return Vec::new();
    };
    format_mismatch_diag("shfmt/format", rel_path, source, formatted)
}

pub(super) fn run_jactionlint(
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

    let Some(output) = run_stdin(repo_root, bin, &args, source) else {
        return Vec::new();
    };
    let Ok(findings) = serde_json::from_slice::<Vec<JactionlintFinding>>(&output.stdout) else {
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
            let fix = item.fix.and_then(|fix| {
                (fix.edits.len() == 1).then(|| {
                    let edit = &fix.edits[0];
                    TextEdit {
                        byte_start: edit.start.min(source.len()),
                        byte_end: edit.end.min(source.len()),
                        replacement: edit.new_text.clone(),
                    }
                })
            });
            Diagnostic {
                rule_id: format!("jactionlint/{suffix}"),
                path: rel_path.to_owned(),
                span,
                severity,
                message: item.message,
                note: None,
                fix,
            }
        })
        .collect()
}

pub(super) fn format_stylua(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Option<String> {
    let mut args = vec!["--stdin-filepath".to_owned(), rel_path.to_owned()];
    if let Some(cfg) = config_path {
        args.push("--config-path".to_owned());
        args.push(cfg.display().to_string());
    }
    args.push("-".to_owned());
    run_formatter(repo_root, bin, &args, source)
}

pub(super) fn run_stylua_check(
    repo_root: &Path,
    bin: &str,
    config_path: Option<&Path>,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let Some(formatted) = format_stylua(repo_root, bin, config_path, rel_path, source) else {
        return Vec::new();
    };
    format_mismatch_diag("stylua/format", rel_path, source, formatted)
}

pub(super) fn format_nixfmt(
    repo_root: &Path,
    bin: &str,
    rel_path: &str,
    source: &str,
) -> Option<String> {
    let args = vec!["--filename".to_owned(), rel_path.to_owned()];
    run_formatter(repo_root, bin, &args, source)
}

pub(super) fn run_nixfmt_check(
    repo_root: &Path,
    bin: &str,
    rel_path: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let Some(formatted) = format_nixfmt(repo_root, bin, rel_path, source) else {
        return Vec::new();
    };
    format_mismatch_diag("nixfmt/format", rel_path, source, formatted)
}

fn format_mismatch_diag(
    rule_id: &str,
    rel_path: &str,
    source: &str,
    formatted: String,
) -> Vec<Diagnostic> {
    if formatted == source {
        return Vec::new();
    }
    let line_count = source.lines().count().max(1);
    let last_col = source.lines().last().map_or(1, |line| line.len() + 1);
    vec![Diagnostic {
        rule_id: rule_id.to_owned(),
        path: rel_path.to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: line_count,
            end_column: last_col,
            byte_start: 0,
            byte_end: source.len(),
        },
        severity: Severity::Error,
        message: "file is not formatted".to_owned(),
        note: None,
        fix: Some(TextEdit {
            byte_start: 0,
            byte_end: source.len(),
            replacement: formatted,
        }),
    }]
}

fn run_formatter(repo_root: &Path, bin: &str, args: &[String], source: &str) -> Option<String> {
    let output = run_stdin(repo_root, bin, args, source)?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn run_stdin(repo_root: &Path, bin: &str, args: &[String], input: &str) -> Option<Output> {
    let mut child = Command::new(bin)
        .current_dir(repo_root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let stdin_pipe = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let bytes = input.as_bytes().to_vec();

    let writer = thread::spawn(move || {
        if let Some(mut pipe) = stdin_pipe {
            let _ = pipe.write_all(&bytes);
        }
    });
    let out_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + ADAPTER_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };

    let _ = writer.join();
    let stdout = out_reader.join().ok()?;
    let stderr = err_reader.join().ok()?;
    Some(Output {
        status,
        stdout,
        stderr,
    })
}

fn line_offset_span(source: &str, line_num: usize, byte_offset: usize, byte_len: usize) -> Span {
    let target = line_num.max(1);
    let mut line_start = 0usize;
    for (idx, line) in source.split_inclusive('\n').enumerate() {
        if idx + 1 == target {
            let trimmed_len = line.trim_end_matches(['\r', '\n']).len();
            let start_in_line = byte_offset.min(trimmed_len);
            let end_in_line = (start_in_line + byte_len).min(trimmed_len);
            return Span {
                line: target,
                column: start_in_line + 1,
                end_line: target,
                end_column: end_in_line + 1,
                byte_start: line_start + start_in_line,
                byte_end: line_start + end_in_line,
            };
        }
        line_start += line.len();
    }
    Span {
        line: target,
        column: byte_offset + 1,
        end_line: target,
        end_column: byte_offset + byte_len + 1,
        byte_start: source.len(),
        byte_end: source.len(),
    }
}

fn point_span(source: &str, line: usize, col: usize, end_line: usize, end_col: usize) -> Span {
    let start_line = line.max(1);
    let start_col = col.max(1);
    let stop_line = end_line.max(start_line);
    let stop_col = if stop_line == start_line {
        end_col.max(start_col)
    } else {
        end_col.max(1)
    };
    let byte_start = line_col_to_byte(source, start_line, start_col);
    let byte_end = line_col_to_byte(source, stop_line, stop_col).max(byte_start);
    Span {
        line: start_line,
        column: start_col,
        end_line: stop_line,
        end_column: stop_col,
        byte_start,
        byte_end,
    }
}

fn line_col_to_byte(source: &str, line_num: usize, col: usize) -> usize {
    let target = line_num.max(1);
    let mut offset = 0usize;
    for (idx, line) in source.split_inclusive('\n').enumerate() {
        if idx + 1 == target {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            return offset + col.saturating_sub(1).min(trimmed.len());
        }
        offset += line.len();
    }
    source.len()
}

struct StagedBuffer {
    temp_dir: TempDir,
    config: PathBuf,
    file: PathBuf,
}

impl StagedBuffer {
    fn create(config_src: &Path, rel_path: &str, source: &str) -> Option<Self> {
        let safe_rel = rel_path.trim_start_matches('/');
        if safe_rel.is_empty() || safe_rel.contains("..") {
            return None;
        }
        let temp_dir = Builder::new().prefix("kiban-hakkiri-").tempdir().ok()?;
        let dir = temp_dir.path();
        let config = dir.join("hakkiri.yaml");
        let file = dir.join(safe_rel);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).ok()?;
        }
        fs::copy(config_src, &config).ok()?;
        fs::write(&file, source.as_bytes()).ok()?;
        Some(Self {
            temp_dir,
            config,
            file,
        })
    }
}
