//! Formats extracted helper bodies from original source text.

/// One physical line inside a rendered helper body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::refactor) struct BodyLine {
    /// Line text without a trailing newline.
    pub(in crate::refactor) text: String,
    /// True when the line starts inside a multi-line literal and must stay at
    /// its exact column.
    pub(in crate::refactor) raw_continuation: bool,
}

/// Dedented helper body lines ready for target-language indentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::refactor) struct RenderedBody {
    /// Ordered physical lines of the body.
    pub(in crate::refactor) lines: Vec<BodyLine>,
}

/// Returns leading spaces or tabs before `byte_start` on its line.
///
/// Returns an empty slice when code appears earlier on the same line.
pub(in crate::refactor) fn leading_line_indent(source: &str, byte_start: usize) -> &str {
    let prefix = source.get(..byte_start).unwrap_or("");
    let line_start = prefix.rfind('\n').map_or(0, |nl| nl + 1);
    let before = prefix.get(line_start..).unwrap_or("");
    if before.bytes().all(|b| matches!(b, b' ' | b'\t')) { before } else { "" }
}

/// Applies byte replacements onto `canonical_slice` and strips shared indent
/// while leaving multi-line literal lines as written.
pub(in crate::refactor) fn synthesize_body_source(
    canonical_slice: &str,
    canonical_indent: &str,
    replacements: &[(usize, usize, String)],
    multiline_literal_spans: &[(usize, usize)],
) -> RenderedBody {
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

    let shifted_literals = shift_literal_spans(multiline_literal_spans, replacements);
    dedent_body_lines(&patched, canonical_indent, &shifted_literals)
}

fn shift_literal_spans(
    literal_spans: &[(usize, usize)],
    replacements: &[(usize, usize, String)],
) -> Vec<(usize, usize)> {
    literal_spans
        .iter()
        .filter_map(|&(lit_start, lit_end)| {
            let mut start_added = 0usize;
            let mut start_removed = 0usize;
            let mut end_added = 0usize;
            let mut end_removed = 0usize;
            for (rep_start, rep_end, rep_text) in replacements {
                match (
                    *rep_end <= lit_start,
                    *rep_start > lit_start && *rep_end < lit_end,
                    *rep_start < lit_end,
                ) {
                    (true, _, _) => {
                        let removed = rep_end.saturating_sub(*rep_start);
                        start_added += rep_text.len();
                        start_removed += removed;
                        end_added += rep_text.len();
                        end_removed += removed;
                    }
                    (false, true, _) => {
                        end_added += rep_text.len();
                        end_removed += rep_end.saturating_sub(*rep_start);
                    }
                    (false, false, true) => return None,
                    (false, false, false) => {}
                }
            }
            let new_start = lit_start
                .saturating_add(start_added)
                .saturating_sub(start_removed);
            let new_end = lit_end
                .saturating_add(end_added)
                .saturating_sub(end_removed);
            (new_start < new_end).then_some((new_start, new_end))
        })
        .collect()
}

struct TaggedLine {
    text: String,
    starts_in_literal: bool,
    ends_in_literal: bool,
}

fn dedent_body_lines(
    raw: &str,
    first_line_indent: &str,
    literal_spans: &[(usize, usize)],
) -> RenderedBody {
    let mut tagged: Vec<TaggedLine> = Vec::new();
    let mut offset = 0usize;
    for (idx, piece) in raw.split_inclusive('\n').enumerate() {
        let without_nl = piece.strip_suffix('\n').unwrap_or(piece);
        let without_cr = without_nl.strip_suffix('\r').unwrap_or(without_nl);
        let line_start = offset;
        let content_end = offset + without_cr.len();
        offset += piece.len();

        let starts_in_literal = literal_spans
            .iter()
            .any(|&(s, e)| s < line_start && line_start < e);
        let ends_in_literal = literal_spans
            .iter()
            .any(|&(s, e)| s <= content_end && content_end < e);
        let text = if idx == 0
            && !starts_in_literal
            && !without_cr.trim().is_empty()
            && !first_line_indent.is_empty()
        {
            format!("{first_line_indent}{without_cr}")
        } else {
            without_cr.to_owned()
        };
        tagged.push(TaggedLine {
            text,
            starts_in_literal,
            ends_in_literal,
        });
    }

    while tagged
        .first()
        .is_some_and(|line| !line.starts_in_literal && line.text.trim().is_empty())
    {
        tagged.remove(0);
    }
    while tagged
        .last()
        .is_some_and(|line| !line.starts_in_literal && line.text.trim().is_empty())
    {
        tagged.pop();
    }

    let common_indent = tagged
        .iter()
        .filter(|line| !line.starts_in_literal && !line.text.trim().is_empty())
        .map(|line| leading_ws_prefix(line.text.as_str()))
        .reduce(common_ws_prefix)
        .unwrap_or("");

    let lines = tagged
        .iter()
        .map(|line| {
            if line.starts_in_literal {
                BodyLine {
                    text: line.text.clone(),
                    raw_continuation: true,
                }
            } else if line.text.trim().is_empty() && !line.ends_in_literal {
                BodyLine {
                    text: String::new(),
                    raw_continuation: false,
                }
            } else {
                let stripped = line
                    .text
                    .strip_prefix(common_indent)
                    .unwrap_or(line.text.as_str());
                let final_text = if line.ends_in_literal {
                    stripped
                } else {
                    stripped.trim_end_matches([' ', '\t'])
                };
                BodyLine {
                    text: final_text.to_owned(),
                    raw_continuation: false,
                }
            }
        })
        .collect();

    RenderedBody { lines }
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
