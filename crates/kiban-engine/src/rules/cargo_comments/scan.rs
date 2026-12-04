use std::collections::BTreeSet;

use kiban_core::diagnostic::Span;
use kiban_syntax::ignore::is_ignore_directive_comment;
use kiban_syntax::{Node, Tree, node_span};

pub(super) struct ScannedManifest {
    pub(super) comment_lines: Vec<(usize, Span)>,
    pub(super) doc_rows: BTreeSet<usize>,
}

struct RawComment {
    row: usize,
    span: Span,
    is_doc_marker: bool,
    is_ignore: bool,
}

pub(super) fn scan_comment_lines(tree: &Tree, source: &[u8]) -> ScannedManifest {
    let mut headers: Vec<(usize, Vec<String>)> = Vec::new();
    let mut raw_comments: Vec<RawComment> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "table" => {
                headers.push((
                    node.start_position().row,
                    table_header_segments(node, source),
                ));
            }
            "table_array_element" => {
                headers.push((node.start_position().row, Vec::new()));
            }
            "comment" if is_full_line_comment(node, source) => {
                if let Ok(text) = node.utf8_text(source) {
                    let trimmed = text.trim_start();
                    raw_comments.push(RawComment {
                        row: node.start_position().row,
                        span: node_span(node),
                        is_doc_marker: is_document_features_comment(trimmed),
                        is_ignore: is_ignore_directive_comment(trimmed),
                    });
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return classify_comments(&mut headers, &mut raw_comments);
            }
        }
    }
}

pub(super) fn count_non_blank_non_doc_lines(source: &[u8], doc_rows: &BTreeSet<usize>) -> usize {
    let text = String::from_utf8_lossy(source);
    text.lines()
        .enumerate()
        .filter(|(row, line)| !line.trim().is_empty() && !doc_rows.contains(row))
        .count()
}

fn classify_comments(
    headers: &mut [(usize, Vec<String>)],
    raw_comments: &mut [RawComment],
) -> ScannedManifest {
    headers.sort_by_key(|(row, _)| *row);
    raw_comments.sort_by_key(|item| item.row);

    let mut preceding_doc_rows = BTreeSet::new();
    let mut idx = 0usize;
    while idx < raw_comments.len() {
        if !raw_comments[idx].is_doc_marker {
            idx += 1;
            continue;
        }
        let mut end = idx;
        while end + 1 < raw_comments.len()
            && raw_comments[end + 1].is_doc_marker
            && raw_comments[end + 1].row == raw_comments[end].row + 1
        {
            end += 1;
        }
        let next_row = raw_comments[end].row + 1;
        if let Ok(pos) = headers.binary_search_by_key(&next_row, |(row, _)| *row)
            && is_document_features_table(&headers[pos].1)
        {
            for item in &raw_comments[idx..=end] {
                preceding_doc_rows.insert(item.row);
            }
        }
        idx = end + 1;
    }

    let mut comment_lines = Vec::new();
    let mut doc_rows = BTreeSet::new();
    for item in raw_comments.iter() {
        let in_doc_table =
            active_header_at(headers, item.row).is_some_and(is_document_features_table);
        let exempt_doc =
            item.is_doc_marker && (in_doc_table || preceding_doc_rows.contains(&item.row));
        if exempt_doc || item.is_ignore {
            doc_rows.insert(item.row);
        } else {
            comment_lines.push((item.row, item.span));
        }
    }

    ScannedManifest {
        comment_lines,
        doc_rows,
    }
}

fn active_header_at(headers: &[(usize, Vec<String>)], row: usize) -> Option<&[String]> {
    let idx = headers.partition_point(|(header_row, _)| *header_row <= row);
    idx.checked_sub(1).map(|pos| headers[pos].1.as_slice())
}

fn table_header_segments(table_node: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut cursor = table_node.walk();
    for child in table_node.children(&mut cursor) {
        if matches!(child.kind(), "bare_key" | "quoted_key" | "dotted_key") {
            let mut segments = Vec::new();
            collect_key_segments(child, source, &mut segments);
            return segments;
        }
    }
    Vec::new()
}

fn collect_key_segments(node: Node<'_>, source: &[u8], out: &mut Vec<String>) {
    match node.kind() {
        "bare_key" => {
            if let Ok(text) = node.utf8_text(source) {
                out.push(text.trim().to_owned());
            }
        }
        "quoted_key" => {
            if let Ok(text) = node.utf8_text(source) {
                let unquoted = text
                    .trim()
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .or_else(|| {
                        text.trim()
                            .strip_prefix('\'')
                            .and_then(|rest| rest.strip_suffix('\''))
                    })
                    .unwrap_or_else(|| text.trim());
                out.push(unquoted.to_owned());
            }
        }
        "dotted_key" => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_key_segments(child, source, out);
            }
        }
        _ => {}
    }
}

fn is_document_features_table(segments: &[String]) -> bool {
    let first = segments.first().map(String::as_str);
    let third = segments.get(2).map(String::as_str);
    (segments.len() == 1 && first == Some("features"))
        || first == Some("dependencies")
        || (first == Some("target") && third == Some("dependencies"))
}

fn is_full_line_comment(node: Node<'_>, source: &[u8]) -> bool {
    let start = node.start_byte().min(source.len());
    let line_start = source[..start]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |pos| pos + 1);
    source[line_start..start]
        .iter()
        .all(|b| matches!(b, b' ' | b'\t'))
}

fn is_document_features_comment(trimmed: &str) -> bool {
    trimmed == "##" || trimmed.starts_with("## ") || trimmed == "#!" || trimmed.starts_with("#! ")
}
