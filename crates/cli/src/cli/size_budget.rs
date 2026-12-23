//! Tunable release binary-size budget check (`kiban check-size`).

#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::Result;
use ctl_core::document::Document;
use ctl_core::view::Present;
use kiban_core::pack::CompositePackSource;
use kiban_core::plan::SizeBudgetConfig;
use kiban_luau::loader::has_config;
use kiban_luau::sandbox::evaluate_plan;
use serde::Serialize;

use super::{CheckSizeArgs, CliOutput, resolve_root, usage_error};

/// Budget evaluation state for one size dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BudgetStatus {
    /// Actual size stays at or below the warning threshold.
    Pass,
    /// Actual size exceeds `max_bytes * warn_ratio` while staying within cap.
    Warn,
    /// Actual size exceeds `max_bytes`.
    Fail,
}

/// Measured bytes and cap status for one dimension (compressed or unpacked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SizeMetricReport {
    /// Measured size in bytes.
    pub actual_bytes: u64,
    /// Configured maximum allowed size in bytes.
    pub max_bytes: u64,
    /// Signed difference (`actual_bytes - max_bytes`); positive means overflow.
    pub delta_bytes: i64,
    /// Warning threshold (`floor(max_bytes * warn_ratio)`).
    pub warn_threshold_bytes: u64,
    /// Pass, warn, or fail status.
    pub status: BudgetStatus,
}

/// One binary section size reported by `size -A` when available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SectionSize {
    /// Section name such as `.rodata` or `.text`.
    pub name: String,
    /// Section size in bytes.
    pub bytes: u64,
}

/// Result of `kiban check-size`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SizeBudgetOutcome {
    /// Inspected binary path.
    pub binary_path: String,
    /// Effective gzip compression level (`1..=9`).
    pub compression_level: u8,
    /// Effective warning ratio (`0.0 < warn_ratio <= 1.0`).
    pub warn_ratio: f64,
    /// Compressed archive byte check.
    pub compressed: SizeMetricReport,
    /// Unpacked stripped binary byte check.
    pub unpacked: SizeMetricReport,
    /// Top binary sections when `size -A` is available on `PATH`.
    pub top_sections: Vec<SectionSize>,
    /// True when both compressed and unpacked sizes stay within cap.
    pub passed: bool,
    /// Human-readable warnings emitted when a metric crosses `warn_ratio`.
    pub warnings: Vec<String>,
}

impl Present for SizeBudgetOutcome {
    fn present(&self) -> Document {
        let mut text = String::new();
        let _ = writeln!(text, "binary: {}", self.binary_path);
        write_metric_line(
            &mut text,
            &format!("compressed (gzip-{})", self.compression_level),
            &self.compressed,
        );
        write_metric_line(&mut text, "unpacked", &self.unpacked);
        for warning in &self.warnings {
            let _ = writeln!(text, "warning: {warning}");
        }
        if !self.top_sections.is_empty() {
            let _ = writeln!(text, "top sections:");
            for section in &self.top_sections {
                let _ = writeln!(text, "  {:16} {} bytes", section.name, section.bytes);
            }
        }
        Document::new().verbatim(text)
    }

    fn exit_code(&self) -> u8 {
        u8::from(!self.passed)
    }
}

pub(super) fn run_check_size_cmd(args: CheckSizeArgs) -> Result<CliOutput> {
    let root = resolve_root(args.dir)?;
    let mut cfg = if has_config(&root) {
        let pack_source = CompositePackSource::for_repo(&root);
        let plan = evaluate_plan(&root, &pack_source)?;
        plan.resolve_size_budget()?
    } else {
        SizeBudgetConfig::default()
    };

    if let Some(val) = args.compressed_max_bytes {
        cfg.compressed_max_bytes = val;
    }
    if let Some(val) = args.unpacked_max_bytes {
        cfg.unpacked_max_bytes = val;
    }
    if let Some(level) = args.compression_level {
        cfg.compression_level = level;
    }
    if let Some(ratio) = args.warn_ratio {
        cfg.warn_ratio = ratio;
    }

    validate_config(&cfg)?;

    let binary_path = resolve_binary_path(&root, args.binary);
    let meta = fs::metadata(&binary_path).map_err(|err| {
        anyhow::anyhow!(
            "cannot read binary metadata at {}: {err}",
            binary_path.display()
        )
    })?;
    if !meta.is_file() {
        return Err(usage_error(format!(
            "binary path {} is not a regular file",
            binary_path.display()
        )));
    }
    let unpacked_bytes = meta.len();
    let compressed_bytes = measure_gzip_bytes(&binary_path, cfg.compression_level)?;
    let top_sections = probe_top_sections(&binary_path);

    let outcome = evaluate_budget(
        &binary_path.display().to_string(),
        &cfg,
        compressed_bytes,
        unpacked_bytes,
        top_sections,
    );
    Ok(CliOutput::SizeBudget(outcome))
}

fn validate_config(cfg: &SizeBudgetConfig) -> Result<()> {
    if !(1..=9).contains(&cfg.compression_level) {
        return Err(usage_error(format!(
            "invalid --compression-level {}; expected 1 through 9",
            cfg.compression_level
        )));
    }
    if !cfg.warn_ratio.is_finite() || cfg.warn_ratio <= 0.0 || cfg.warn_ratio > 1.0 {
        return Err(usage_error(format!(
            "invalid --warn-ratio {}; expected a finite number in (0.0, 1.0]",
            cfg.warn_ratio
        )));
    }
    Ok(())
}

fn resolve_binary_path(root: &Path, explicit: Option<PathBuf>) -> PathBuf {
    match explicit {
        Some(path) if path.is_absolute() || path.is_file() => path,
        Some(path) => root.join(path),
        None => root.join("target").join("release").join("kiban"),
    }
}

fn measure_gzip_bytes(binary_path: &Path, level: u8) -> Result<u64> {
    let level_flag = format!("-{level}");
    let mut child = Command::new("gzip")
        .arg(&level_flag)
        .arg("-c")
        .arg(binary_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| anyhow::anyhow!("failed to run gzip: {err}"))?;

    let mut total: u64 = 0;
    if let Some(mut stdout) = child.stdout.take() {
        let mut buf = [0u8; 8 * 1024];
        loop {
            let read = stdout.read(&mut buf)?;
            if read == 0 {
                break;
            }
            total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        }
    }

    let output = child.wait_with_output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow::anyhow!(
            "gzip {level_flag} failed with status {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    Ok(total)
}

fn probe_top_sections(binary_path: &Path) -> Vec<SectionSize> {
    let Ok(output) = Command::new("size")
        .arg("-A")
        .arg(binary_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_size_sections(&String::from_utf8_lossy(&output.stdout))
}

fn parse_size_sections(raw: &str) -> Vec<SectionSize> {
    let mut sections = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        if !name.starts_with('.') && !name.starts_with("__") {
            continue;
        }
        let Some(bytes) = parts.next().and_then(|val| val.parse::<u64>().ok()) else {
            continue;
        };
        if bytes > 0 {
            sections.push(SectionSize {
                name: name.to_owned(),
                bytes,
            });
        }
    }
    sections.sort_by(|left, right| {
        right
            .bytes
            .cmp(&left.bytes)
            .then_with(|| left.name.cmp(&right.name))
    });
    sections.truncate(6);
    sections
}

fn evaluate_budget(
    binary_path: &str,
    cfg: &SizeBudgetConfig,
    compressed_bytes: u64,
    unpacked_bytes: u64,
    top_sections: Vec<SectionSize>,
) -> SizeBudgetOutcome {
    let compressed = evaluate_metric(compressed_bytes, cfg.compressed_max_bytes, cfg.warn_ratio);
    let unpacked = evaluate_metric(unpacked_bytes, cfg.unpacked_max_bytes, cfg.warn_ratio);
    let mut warnings = Vec::new();
    if compressed.status == BudgetStatus::Warn {
        warnings.push(format!(
            "compressed size {} bytes exceeds {:.0}% of {} byte cap ({} bytes headroom left)",
            compressed.actual_bytes,
            cfg.warn_ratio * 100.0,
            compressed.max_bytes,
            compressed.max_bytes.saturating_sub(compressed.actual_bytes),
        ));
    }
    if unpacked.status == BudgetStatus::Warn {
        warnings.push(format!(
            "unpacked size {} bytes exceeds {:.0}% of {} byte cap ({} bytes headroom left)",
            unpacked.actual_bytes,
            cfg.warn_ratio * 100.0,
            unpacked.max_bytes,
            unpacked.max_bytes.saturating_sub(unpacked.actual_bytes),
        ));
    }
    let passed = compressed.status != BudgetStatus::Fail && unpacked.status != BudgetStatus::Fail;
    SizeBudgetOutcome {
        binary_path: binary_path.to_owned(),
        compression_level: cfg.compression_level,
        warn_ratio: cfg.warn_ratio,
        compressed,
        unpacked,
        top_sections,
        passed,
        warnings,
    }
}

fn evaluate_metric(actual_bytes: u64, max_bytes: u64, warn_ratio: f64) -> SizeMetricReport {
    let warn_threshold_bytes = compute_warn_threshold(max_bytes, warn_ratio);
    let status = if actual_bytes > max_bytes {
        BudgetStatus::Fail
    } else if actual_bytes > warn_threshold_bytes {
        BudgetStatus::Warn
    } else {
        BudgetStatus::Pass
    };
    let delta_bytes = compute_signed_delta(actual_bytes, max_bytes);
    SizeMetricReport {
        actual_bytes,
        max_bytes,
        delta_bytes,
        warn_threshold_bytes,
        status,
    }
}

fn compute_warn_threshold(max_bytes: u64, warn_ratio: f64) -> u64 {
    let scaled_bps = (warn_ratio * 10_000.0).floor();
    let bps = if scaled_bps <= 0.0 {
        0u128
    } else if scaled_bps >= 10_000.0 {
        10_000u128
    } else {
        // Scaled ratio is bounded in [0, 10_000], so formatting as integer
        // string avoids lossy float-to-int `as` casts.
        format!("{scaled_bps:.0}").parse::<u128>().unwrap_or(10_000)
    };
    let product = u128::from(max_bytes).saturating_mul(bps) / 10_000;
    u64::try_from(product).unwrap_or(max_bytes)
}

fn compute_signed_delta(actual_bytes: u64, max_bytes: u64) -> i64 {
    if actual_bytes >= max_bytes {
        let diff = actual_bytes.saturating_sub(max_bytes);
        i64::try_from(diff).unwrap_or(i64::MAX)
    } else {
        let diff = max_bytes.saturating_sub(actual_bytes);
        i64::try_from(diff).map_or(i64::MIN, |val| -val)
    }
}

fn write_metric_line(out: &mut String, label: &str, report: &SizeMetricReport) {
    let tag = match report.status {
        BudgetStatus::Pass => "PASS",
        BudgetStatus::Warn => "WARN",
        BudgetStatus::Fail => "FAIL",
    };
    let delta_desc = if report.delta_bytes > 0 {
        format!("+{} bytes over cap", report.delta_bytes)
    } else {
        format!("{} bytes free", report.delta_bytes.unsigned_abs())
    };
    let _ = writeln!(
        out,
        "{label}: [{tag}] {} / {} bytes ({delta_desc})",
        report.actual_bytes, report.max_bytes
    );
}
