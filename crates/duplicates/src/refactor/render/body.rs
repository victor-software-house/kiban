//! Formats extracted helper bodies from original source text.

/// Returns leading spaces or tabs before `byte_start` on its line.
///
/// Returns an empty slice when code appears earlier on the same line.
pub(in crate::refactor) fn leading_line_indent(source: &str, byte_start: usize) -> &str {
    let prefix = source.get(..byte_start).unwrap_or("");
    let line_start = prefix.rfind('\n').map_or(0, |nl| nl + 1);
    let before = prefix.get(line_start..).unwrap_or("");
    if before.bytes().all(|b| matches!(b, b' ' | b'\t')) { before } else { "" }
}

/// Applies byte replacements onto `canonical_slice` and strips shared indent.
pub(in crate::refactor) fn synthesize_body_source(
    canonical_slice: &str,
    canonical_indent: &str,
    replacements: &[(usize, usize, String)],
) -> String {
    let mut patched = String::with_capacity(canonical_slice.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in replacements {
        if *start >= cursor && *end <= canonical_slice.len() && *start <= *end {
            if let Some(chunk) = canonical_slice.get(cursor..*start) {
                patched.push_str(chunk);
            }
            patched.push_str(replacement);
            cursor = *end;
        }
    }
    if let Some(tail) = canonical_slice.get(cursor..) {
        patched.push_str(tail);
    }
    dedent_body_lines(&patched, canonical_indent)
}

fn dedent_body_lines(raw: &str, first_line_indent: &str) -> String {
    let mut raw_lines: Vec<String> = raw
        .lines()
        .enumerate()
        .map(|(idx, line)| {
            let trimmed_cr = line.trim_end_matches('\r');
            if idx == 0 && !trimmed_cr.trim().is_empty() && !first_line_indent.is_empty() {
                format!("{first_line_indent}{trimmed_cr}")
            } else {
                trimmed_cr.to_owned()
            }
        })
        .collect();
    while raw_lines.first().is_some_and(|line| line.trim().is_empty()) {
        raw_lines.remove(0);
    }
    while raw_lines.last().is_some_and(|line| line.trim().is_empty()) {
        raw_lines.pop();
    }
    let common_indent = raw_lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_ws_prefix(line.as_str()))
        .reduce(common_ws_prefix)
        .unwrap_or("");
    let dedented: Vec<&str> = raw_lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                ""
            } else {
                line.strip_prefix(common_indent)
                    .unwrap_or(line)
                    .trim_end_matches([' ', '\t'])
            }
        })
        .collect();
    dedented.join("\n")
}

fn leading_ws_prefix(line: &str) -> &str {
    let len = line
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    line.get(..len).unwrap_or("")
}

fn common_ws_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let shared = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    a.get(..shared).unwrap_or("")
}
