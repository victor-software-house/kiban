//! Rust module path math and `mod` insertion helpers.

use std::{collections::BTreeMap, str::Chars};

use kiban_core::plan::ByteEdit;

/// Parsed Rust crate root and module segments for one `.rs` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RustModuleLoc {
    pub(crate) crate_prefix: String,
    pub(crate) segments: Vec<String>,
}

/// Parses a repo-relative Rust file path into crate root and segments.
#[must_use]
pub(crate) fn parse_rust_module(rel_path: &str) -> RustModuleLoc {
    let norm = rel_path.replace('\\', "/");
    let (crate_prefix, inside_src) = norm.rfind("/src/").map_or_else(
        || {
            norm.strip_prefix("src/")
                .map_or((String::new(), norm.as_str()), |rest| (String::new(), rest))
        },
        |idx| {
            let prefix = norm.get(..=idx).unwrap_or("").to_owned();
            let rest = norm.get(idx + "/src/".len()..).unwrap_or("");
            (prefix, rest)
        },
    );

    let without_ext = inside_src.strip_suffix(".rs").unwrap_or(inside_src);
    let mut segments: Vec<String> = without_ext
        .split('/')
        .filter(|seg| !seg.is_empty())
        .map(str::to_owned)
        .collect();
    match segments.as_slice() {
        [single] if single == "lib" || single == "main" => segments.clear(),
        _ => {
            if segments.last().is_some_and(|last| last == "mod") {
                let _ = segments.pop();
            }
        }
    }
    RustModuleLoc {
        crate_prefix,
        segments,
    }
}

/// Computes the shortest Rust `use` module path from `from_file` to `to_file`.
#[must_use]
pub(crate) fn rust_use_prefix(from_file: &str, to_file: &str) -> String {
    let from = parse_rust_module(from_file);
    let to = parse_rust_module(to_file);
    if from.crate_prefix == to.crate_prefix {
        let is_child =
            to.segments.len() == from.segments.len() + 1 && to.segments.starts_with(&from.segments);
        let is_parent =
            from.segments.len() == to.segments.len() + 1 && from.segments.starts_with(&to.segments);
        let is_sibling = !from.segments.is_empty()
            && from.segments.len() == to.segments.len()
            && from.segments.get(..from.segments.len() - 1)
                == to.segments.get(..to.segments.len() - 1);
        match (is_child, is_parent, is_sibling, to.segments.last()) {
            (true, _, _, Some(leaf)) => return format!("self::{leaf}"),
            (_, true, _, _) => return "super".to_owned(),
            (_, _, true, Some(leaf)) => return format!("super::{leaf}"),
            _ => {}
        }
    }
    if to.segments.is_empty() {
        "crate".to_owned()
    } else {
        format!("crate::{}", to.segments.join("::"))
    }
}

/// Picks the smallest Rust access level (`pub(super)` or `pub(crate)`).
#[must_use]
pub(crate) fn rust_minimal_visibility(source_path: &str, target_path: &str) -> &'static str {
    let src = parse_rust_module(source_path);
    let tgt = parse_rust_module(target_path);
    if src.crate_prefix != tgt.crate_prefix {
        return "pub(crate)";
    }
    let same_parent = !src.segments.is_empty()
        && src.segments.len() == tgt.segments.len()
        && src.segments.get(..src.segments.len() - 1) == tgt.segments.get(..tgt.segments.len() - 1);
    let parent_child = (tgt.segments.len() == src.segments.len() + 1
        && tgt.segments.starts_with(&src.segments))
        || (src.segments.len() == tgt.segments.len() + 1
            && src.segments.starts_with(&tgt.segments));
    if same_parent || parent_child { "pub(super)" } else { "pub(crate)" }
}

/// Finds the Rust parent file that needs `mod <target>;` for a new file.
#[must_use]
pub(crate) fn find_rust_parent_mod_file(
    target_path: &str,
    workspace_sources: &BTreeMap<String, String>,
) -> Option<(String, String)> {
    let loc = parse_rust_module(target_path);
    let mod_name = loc.segments.last()?.clone();
    let parent_segs = loc.segments.get(..loc.segments.len() - 1)?;

    let candidates: Vec<String> = if parent_segs.is_empty() {
        vec![
            format!("{}src/lib.rs", loc.crate_prefix),
            format!("{}src/main.rs", loc.crate_prefix),
        ]
    } else {
        let joined = parent_segs.join("/");
        vec![
            format!("{}src/{joined}.rs", loc.crate_prefix),
            format!("{}src/{joined}/mod.rs", loc.crate_prefix),
        ]
    };

    candidates
        .into_iter()
        .find(|cand| workspace_sources.contains_key(cand))
        .map(|parent| (parent, mod_name))
}

/// Returns `true` when `parent_source` already declares `mod <mod_name>;`.
#[must_use]
pub(crate) fn parent_has_mod_decl(parent_source: &str, mod_name: &str) -> bool {
    let needle = format!("mod {mod_name};");
    parent_source.lines().any(|raw| {
        let trimmed = raw.trim();
        !trimmed.starts_with("//")
            && (trimmed == needle || trimmed.ends_with(&format!(" {needle}")))
    })
}

/// Updates bracket depth across one `#![...]` inner attribute line.
#[must_use]
pub(crate) fn advance_rust_attr_depth(line: &str, mut depth: usize) -> usize {
    let mut chars = line.chars();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            match (escaped, ch) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                (false, _) => {}
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '/' if chars.as_str().starts_with('/') => break,
            '\'' => skip_rust_char_literal(&mut chars),
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

fn skip_rust_char_literal(chars: &mut Chars<'_>) {
    let mut lookahead = chars.clone();
    match (lookahead.next(), lookahead.next(), lookahead.next()) {
        (Some('\\'), Some(_), Some('\'')) => {
            let _ = chars.next();
            let _ = chars.next();
            let _ = chars.next();
        }
        (Some(ch), Some('\''), _) if ch != '\'' => {
            let _ = chars.next();
            let _ = chars.next();
        }
        _ => {}
    }
}

/// Builds a [`ByteEdit`] adding `mod_decl` after existing `mod` lines.
#[must_use]
pub(crate) fn rust_mod_insertion_edit(parent_source: &str, mod_decl: &str) -> ByteEdit {
    let mut last_mod_end: Option<usize> = None;
    let mut header_end = 0usize;
    let mut offset = 0usize;
    let mut in_leading_header = true;
    let mut attr_depth = 0usize;

    for raw_line in parent_source.split_inclusive('\n') {
        let trimmed = raw_line.trim();
        let line_end = offset + raw_line.len();
        match (attr_depth > 0, is_rust_mod_decl_line(trimmed)) {
            (true, _) => {
                attr_depth = advance_rust_attr_depth(trimmed, attr_depth);
                if attr_depth == 0 {
                    header_end = line_end;
                }
            }
            (false, true) => {
                last_mod_end = Some(line_end);
                in_leading_header = false;
            }
            (false, false) if in_leading_header && trimmed.starts_with("#![") => {
                attr_depth = advance_rust_attr_depth(trimmed, 0);
                if attr_depth == 0 {
                    header_end = line_end;
                }
            }
            (false, false) if in_leading_header && is_rust_header_comment_or_blank(trimmed) => {
                header_end = line_end;
            }
            (false, false) if !trimmed.is_empty() => {
                in_leading_header = false;
            }
            (false, false) => {}
        }
        offset = line_end;
    }

    let insert_at = last_mod_end.unwrap_or(header_end);
    let prefix = if insert_at > 0
        && parent_source
            .as_bytes()
            .get(insert_at - 1)
            .is_none_or(|&b| b != b'\n')
    {
        "\n"
    } else {
        ""
    };
    ByteEdit {
        start: insert_at,
        end: insert_at,
        replacement: format!("{prefix}{mod_decl}\n"),
    }
}

pub(super) fn is_rust_child_of(child_path: &str, parent_path: &str) -> bool {
    let child = parse_rust_module(child_path);
    let parent = parse_rust_module(parent_path);
    child.crate_prefix == parent.crate_prefix
        && child.segments.len() == parent.segments.len() + 1
        && child.segments.starts_with(&parent.segments)
}

fn is_rust_header_comment_or_blank(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with("//!")
        || (trimmed.starts_with("//") && !trimmed.starts_with("///"))
}

fn is_rust_mod_decl_line(trimmed: &str) -> bool {
    let rest = trimmed.strip_prefix("pub(").map_or_else(
        || {
            trimmed
                .strip_prefix("pub ")
                .map_or(trimmed, str::trim_start)
        },
        |after| {
            after
                .split_once(')')
                .map_or(trimmed, |(_, tail)| tail.trim_start())
        },
    );
    rest.starts_with("mod ") && rest.ends_with(';')
}
