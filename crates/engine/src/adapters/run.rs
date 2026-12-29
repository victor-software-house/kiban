//! Tool formatters, stdin runner, and span helpers.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use kiban_core::{
    diagnostic::{Diagnostic, Span, TextEdit},
    plan::Severity,
};
use tempfile::{Builder, TempDir};

const ADAPTER_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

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
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }]
}

fn run_formatter(repo_root: &Path, bin: &str, args: &[String], source: &str) -> Option<String> {
    let output = run_stdin(repo_root, bin, args, source)?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn spawn_pipe_reader<R: Read + Send + 'static>(pipe: Option<R>) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut reader) = pipe {
            let _ = reader.read_to_end(&mut buf);
        }
        buf
    })
}

pub(super) fn run_stdin(
    repo_root: &Path,
    bin: &str,
    args: &[String],
    input: &str,
) -> Option<Output> {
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
    let out_reader = spawn_pipe_reader(stdout_pipe);
    let err_reader = spawn_pipe_reader(stderr_pipe);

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

pub(super) fn line_offset_span(
    source: &str,
    line_num: usize,
    byte_offset: usize,
    byte_len: usize,
) -> Span {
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

pub(super) fn point_span(
    source: &str,
    line: usize,
    col: usize,
    end_line: usize,
    end_col: usize,
) -> Span {
    let start_line = line.max(1);
    let start_col = col.max(1);
    let stop_line = end_line.max(start_line);
    let stop_col = if stop_line == start_line { end_col.max(start_col) } else { end_col.max(1) };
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

pub(super) struct StagedBuffer {
    pub(super) temp_dir: TempDir,
    pub(super) config: PathBuf,
    pub(super) file: PathBuf,
}

impl StagedBuffer {
    pub(super) fn create(config_src: &Path, rel_path: &str, source: &str) -> Option<Self> {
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
