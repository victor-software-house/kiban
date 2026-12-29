//! Relative Markdown `#L<line>` link check.

#[cfg(test)]
mod tests;

use std::{fs, path::Path};

use globset::{Glob, GlobSet, GlobSetBuilder};
use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use regex::Regex;

use crate::{config::LineAnchorConfig, line_span};

/// Scans `markdown_paths` (repo-relative) matching `config.globs` minus
/// `config.ignore` and verifies relative `#L<line>` and `#L<start>-L<end>`
/// links.
#[must_use]
pub fn check_line_anchors(
    repo_root: &Path,
    markdown_paths: &[String],
    config: &LineAnchorConfig,
) -> Vec<Diagnostic> {
    let Some(link_re) = (config.enabled && config.severity != Severity::Off)
        .then(|| {
            Regex::new(
                r"\]\(([^)\s]+#L(\d+)(?:-L(\d+))?)\)|^\s*\[[^\]]+\]:\s*([^\s]+#L(\d+)(?:-L(\d+))?)",
            )
            .ok()
        })
        .flatten()
    else {
        return Vec::new();
    };
    let include = build_set(&config.globs);
    let ignore = build_set(&config.ignore);

    let mut diags = Vec::new();
    for rel_md in markdown_paths {
        if !include.is_match(rel_md) || ignore.is_match(rel_md) {
            continue;
        }
        let Ok(content) = fs::read_to_string(repo_root.join(rel_md)) else {
            continue;
        };
        check_markdown_content(
            repo_root,
            rel_md,
            &content,
            &link_re,
            config.severity,
            &mut diags,
        );
    }
    diags
}

/// Checks relative `#L` anchors inside one Markdown file's text.
pub fn check_markdown_content(
    repo_root: &Path,
    rel_md: &str,
    content: &str,
    link_re: &Regex,
    severity: Severity,
    diags: &mut Vec<Diagnostic>,
) {
    let md_dir = Path::new(rel_md).parent().unwrap_or_else(|| Path::new(""));
    let mut in_fence = false;

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        for caps in link_re.captures_iter(line) {
            let (raw_target, start_str, end_opt) = if let Some(m) = caps.get(1) {
                (
                    m.as_str(),
                    caps.get(2).map_or("0", |c| c.as_str()),
                    caps.get(3).map(|c| c.as_str()),
                )
            } else if let Some(m) = caps.get(4) {
                (
                    m.as_str(),
                    caps.get(5).map_or("0", |c| c.as_str()),
                    caps.get(6).map(|c| c.as_str()),
                )
            } else {
                continue;
            };

            if raw_target.starts_with("http://")
                || raw_target.starts_with("https://")
                || raw_target.starts_with("mailto:")
            {
                continue;
            }
            let Some((file_part, _)) = raw_target.split_once("#L") else {
                continue;
            };
            if file_part.is_empty() {
                continue;
            }

            let start: usize = start_str.parse().unwrap_or(0);
            let end: usize = end_opt.and_then(|s| s.parse().ok()).unwrap_or(start);

            let clean_part = file_part.split_once('?').map_or(file_part, |(p, _)| p);
            let decoded_part = clean_part.replace("%20", " ");
            let resolved = decoded_part.strip_prefix('/').map_or_else(
                || repo_root.join(md_dir).join(&decoded_part),
                |abs| repo_root.join(abs),
            );
            let canonical_root = repo_root.canonicalize().ok();
            let confined_target = resolved.canonicalize().ok().filter(|canon| {
                canonical_root
                    .as_ref()
                    .is_some_and(|root| canon.starts_with(root))
            });
            let Some(target_text) = confined_target
                .as_deref()
                .and_then(|path| fs::read_to_string(path).ok())
            else {
                diags.push(Diagnostic {
                    rule_id: "docs/line-anchor".to_owned(),
                    severity,
                    path: rel_md.to_owned(),
                    span: line_span(idx + 1),
                    message: format!("broken line-anchor target {raw_target:?}: file not found"),
                    note: Some("fix the relative path or remove the stale anchor".to_owned()),
                    fix: None,
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
                continue;
            };

            let line_count = target_text.lines().count();
            if start == 0 || end < start || end > line_count {
                diags.push(Diagnostic {
                    rule_id: "docs/line-anchor".to_owned(),
                    severity,
                    path: rel_md.to_owned(),
                    span: line_span(idx + 1),
                    message: format!(
                        "line anchor {raw_target:?} out of bounds (target has {line_count} lines)"
                    ),
                    note: Some(format!("use a range within 1..={line_count}")),
                    fix: None,
                    related: Vec::new(),
                    rich_message: None,
                    rich_note: None,
                });
            }
        }
    }
}

fn build_set(patterns: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        if let Ok(glob) = Glob::new(pat) {
            builder.add(glob);
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}
