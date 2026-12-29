//! Leading file header extraction (licenses, build tags, pragmas, shebangs).

use std::fmt::Write as _;

use kiban_core::{error::KibanError, plan::ExtractToFileConfig};
use kiban_syntax::lang::Language;
use regex::Regex;

/// Extracts leading header blocks (Software Package Data Exchange (SPDX) lines,
/// license comments, build tags, shebangs, pragmas) matching
/// `config.header_patterns` for `lang`.
///
/// Returns `Ok(None)` when `config.preserve_headers` is `false` or when no
/// leading header matches.
///
/// # Errors
///
/// Returns [`KibanError::InvalidPattern`] if a configured header regex fails to
/// compile.
pub(crate) fn extract_leading_headers(
    source: &str,
    lang: Language,
    config: &ExtractToFileConfig,
) -> Result<Option<String>, KibanError> {
    let raw_patterns = if config.preserve_headers {
        config.patterns_for_language(lang.as_str())
    } else {
        Vec::new()
    };
    if raw_patterns.is_empty() {
        return Ok(None);
    }
    let regexes = compile_header_regexes(&raw_patterns)?;
    let matched: Vec<String> = collect_leading_header_blocks(source, lang)
        .into_iter()
        .filter(|block| {
            block
                .lines()
                .any(|line| regexes.iter().any(|re| re.is_match(line.trim())))
        })
        .collect();
    Ok((!matched.is_empty()).then(|| {
        let mut joined = String::new();
        for block in &matched {
            if !joined.is_empty() {
                let _ = writeln!(joined);
            }
            let _ = writeln!(joined, "{block}");
        }
        joined.trim_end().to_owned()
    }))
}

fn compile_header_regexes(patterns: &[&str]) -> Result<Vec<Regex>, KibanError> {
    patterns
        .iter()
        .map(|pat| {
            Regex::new(pat)
                .map_err(|err| KibanError::invalid_pattern("header_patterns regex", *pat, err))
        })
        .collect()
}

/// Splits the leading non-code prologue of `source` into blank-line-separated
/// header blocks. Stops at the first code, import, or package line.
fn collect_leading_header_blocks(source: &str, lang: Language) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut in_block_comment = false;

    for (idx, &raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if in_block_comment {
            current.push(raw_line);
            if trimmed.contains("*/") {
                in_block_comment = false;
            }
            continue;
        }
        if trimmed.is_empty() {
            if !current.is_empty() {
                blocks.push(current.join("\n"));
                current.clear();
            }
            continue;
        }
        if is_block_comment_start(trimmed) {
            current.push(raw_line);
            if !trimmed.contains("*/") {
                in_block_comment = true;
            }
            continue;
        }
        if is_header_candidate_line(trimmed, idx, lang) {
            current.push(raw_line);
            continue;
        }
        // Stop at the first code line. Drop `current` when it sits directly
        // above that declaration with no blank gap, unless it is a directive.
        if !current.is_empty() && !is_attached_decl_comment(&current, lang) {
            blocks.push(current.join("\n"));
        }
        current.clear();
        break;
    }

    if !current.is_empty() {
        blocks.push(current.join("\n"));
    }
    blocks
}

fn is_block_comment_start(trimmed: &str) -> bool {
    trimmed.starts_with("/*")
}

fn is_header_candidate_line(trimmed: &str, line_idx: usize, lang: Language) -> bool {
    if line_idx == 0 && trimmed.starts_with("#!") && !trimmed.starts_with("#![") {
        return true;
    }
    match lang {
        Language::Rust => trimmed.starts_with("//") || trimmed.starts_with("#!["),
        Language::Go | Language::Swift => trimmed.starts_with("//"),
        Language::TypeScript | Language::Tsx => {
            trimmed.starts_with("//") || is_ts_directive_prologue(trimmed)
        }
        Language::Luau => trimmed.starts_with("--"),
        Language::Bash => trimmed.starts_with('#') || trimmed.starts_with("set -"),
        Language::Python | Language::Nix | Language::Toml | Language::Yaml => {
            trimmed.starts_with('#')
        }
    }
}

fn is_ts_directive_prologue(trimmed: &str) -> bool {
    matches!(
        trimmed.trim_end_matches(';'),
        r#""use strict""#
            | "'use strict'"
            | r#""use client""#
            | "'use client'"
            | r#""use server""#
            | "'use server'"
    )
}

fn is_attached_decl_comment(block: &[&str], lang: Language) -> bool {
    let first = block.first().map_or("", |s| s.trim());
    match lang {
        Language::Rust => first.starts_with("///") || first.starts_with("/**"),
        Language::TypeScript | Language::Tsx => first.starts_with("/**"),
        Language::Go => {
            !first.starts_with("//go:build")
                && !first.starts_with("// +build")
                && !first.starts_with("//+build")
                && !first.contains("SPDX-License-Identifier")
                && !first.to_ascii_lowercase().contains("copyright")
                && !first.to_ascii_lowercase().contains("license")
        }
        Language::Python
        | Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml
        | Language::Luau
        | Language::Swift => false,
    }
}
