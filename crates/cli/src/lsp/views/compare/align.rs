//! Hole match and line gap helpers for clone compare.

use std::collections::BTreeMap;

use kiban_duplicates::ClusterSite;
use kiban_syntax::{Node, Parser, lang::Language};

use super::{GapHighlightDto, GapReason, GapSide, HoleHighlightDto};
use crate::lsp::{
    convert::byte_offset_to_position,
    proto::{Position, Range},
    views::slice_for_site,
};

struct LeafToken {
    node_name: &'static str,
    text: String,
    byte_start: usize,
    byte_end: usize,
}

pub(in crate::lsp::views) fn compute_holes_and_gaps(
    lang: Option<Language>,
    left: (&str, &ClusterSite, usize),
    right: (&str, &ClusterSite, usize),
) -> (Vec<HoleHighlightDto>, Vec<GapHighlightDto>) {
    let (left_src, left_site, left_slice_start) = left;
    let (right_src, right_site, right_slice_start) = right;
    let holes = lang.map_or_default(|builtin| {
        let left_leaves = extract_site_leaves(builtin, left_src, left_site);
        let right_leaves = extract_site_leaves(builtin, right_src, right_site);
        align_leaf_holes(
            left_src,
            left_slice_start,
            &left_leaves,
            right_src,
            right_slice_start,
            &right_leaves,
        )
    });

    let left_slice = slice_for_site(left_src, left_site);
    let right_slice = slice_for_site(right_src, right_site);
    let gaps = if holes.is_empty() {
        compute_line_gaps(
            left_slice,
            left_site.span.line.saturating_sub(left_slice_start),
            right_slice,
            right_site.span.line.saturating_sub(right_slice_start),
        )
    } else {
        Vec::new()
    };
    (holes, gaps)
}

fn extract_site_leaves(lang: Language, source: &str, site: &ClusterSite) -> Vec<LeafToken> {
    let mut parser = Parser::new();
    let Some(tree) = lang
        .try_grammar()
        .filter(|grammar| parser.set_language(grammar).is_ok())
        .and_then(|_| parser.parse(source, None))
    else {
        return Vec::new();
    };
    collect_leaves_in_range(
        lang,
        tree.root_node(),
        source.as_bytes(),
        site.span.byte_start,
        site.span.byte_end,
    )
}

fn collect_leaves_in_range(
    lang: Language,
    root: Node<'_>,
    bytes: &[u8],
    range_start: usize,
    range_end: usize,
) -> Vec<LeafToken> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let is_atomic_string = matches!(
            node.kind(),
            "string_literal"
                | "raw_string_literal"
                | "string"
                | "interpreted_string_literal"
                | "template_string"
        );
        if (node.child_count() == 0 || is_atomic_string)
            && !node.is_extra()
            && node.start_byte() >= range_start
            && node.end_byte() <= range_end
            && let Some(text) = bytes
                .get(node.start_byte()..node.end_byte())
                .and_then(|slice| str::from_utf8(slice).ok())
        {
            out.push(LeafToken {
                node_name: lang.node_kind_name(node.kind_id()).unwrap_or(""),
                text: text.to_owned(),
                byte_start: node.start_byte(),
                byte_end: node.end_byte(),
            });
            if is_atomic_string {
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        return out;
                    }
                }
                continue;
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

fn align_leaf_holes(
    left_src: &str,
    left_slice_start: usize,
    left_leaves: &[LeafToken],
    right_src: &str,
    right_slice_start: usize,
    right_leaves: &[LeafToken],
) -> Vec<HoleHighlightDto> {
    if left_leaves.is_empty()
        || left_leaves.len() != right_leaves.len()
        || !left_leaves
            .iter()
            .zip(right_leaves)
            .all(|(l, r)| l.node_name == r.node_name)
    {
        return Vec::new();
    }
    let left_offset = u32::try_from(left_slice_start.saturating_sub(1)).unwrap_or(0);
    let right_offset = u32::try_from(right_slice_start.saturating_sub(1)).unwrap_or(0);
    let mut pair_to_param: BTreeMap<(&str, &str), String> = BTreeMap::new();
    let mut holes = Vec::new();

    for (l, r) in left_leaves.iter().zip(right_leaves) {
        if l.text == r.text {
            continue;
        }
        let next_idx = pair_to_param.len();
        let param_name = pair_to_param
            .entry((l.text.as_str(), r.text.as_str()))
            .or_insert_with(|| format!("p{next_idx}"))
            .clone();
        holes.push(HoleHighlightDto {
            param_name,
            left_range: byte_range_in_slice(left_src, l.byte_start, l.byte_end, left_offset),
            right_range: byte_range_in_slice(right_src, r.byte_start, r.byte_end, right_offset),
            left_text: l.text.clone(),
            right_text: r.text.clone(),
        });
    }
    holes
}

fn byte_range_in_slice(source: &str, start: usize, end: usize, line_offset: u32) -> Range {
    let start_pos = byte_offset_to_position(source, start);
    let end_pos = byte_offset_to_position(source, end);
    Range {
        start: Position {
            line: start_pos.line.saturating_sub(line_offset),
            character: start_pos.character,
        },
        end: Position {
            line: end_pos.line.saturating_sub(line_offset),
            character: end_pos.character,
        },
    }
}

fn compute_line_gaps(
    left_slice: &str,
    left_base_line: usize,
    right_slice: &str,
    right_base_line: usize,
) -> Vec<GapHighlightDto> {
    let left_lines: Vec<&str> = left_slice.lines().map(str::trim).collect();
    let right_lines: Vec<&str> = right_slice.lines().map(str::trim).collect();
    if left_lines.len() == right_lines.len()
        && left_lines.iter().zip(&right_lines).all(|(a, b)| a == b)
    {
        return Vec::new();
    }
    let (m, n) = (left_lines.len(), right_lines.len());
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            let val = if left_lines.get(i) == right_lines.get(j) {
                dp.get(i + 1)
                    .and_then(|row| row.get(j + 1))
                    .copied()
                    .unwrap_or(0)
                    + 1
            } else {
                let down = dp
                    .get(i + 1)
                    .and_then(|row| row.get(j))
                    .copied()
                    .unwrap_or(0);
                let across = dp
                    .get(i)
                    .and_then(|row| row.get(j + 1))
                    .copied()
                    .unwrap_or(0);
                down.max(across)
            };
            if let Some(cell) = dp.get_mut(i).and_then(|row| row.get_mut(j)) {
                *cell = val;
            }
        }
    }

    let mut gaps = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if left_lines.get(i) == right_lines.get(j) {
            i += 1;
            j += 1;
        } else {
            let down = dp
                .get(i + 1)
                .and_then(|row| row.get(j))
                .copied()
                .unwrap_or(0);
            let across = dp
                .get(i)
                .and_then(|row| row.get(j + 1))
                .copied()
                .unwrap_or(0);
            if down >= across {
                gaps.push(GapHighlightDto {
                    side: GapSide::Left,
                    line: u32::try_from(left_base_line + i).unwrap_or(0),
                    reason: GapReason::Deleted,
                });
                i += 1;
            } else {
                gaps.push(GapHighlightDto {
                    side: GapSide::Right,
                    line: u32::try_from(right_base_line + j).unwrap_or(0),
                    reason: GapReason::Inserted,
                });
                j += 1;
            }
        }
    }
    for rem in i..m {
        gaps.push(GapHighlightDto {
            side: GapSide::Left,
            line: u32::try_from(left_base_line + rem).unwrap_or(0),
            reason: GapReason::Deleted,
        });
    }
    for rem in j..n {
        gaps.push(GapHighlightDto {
            side: GapSide::Right,
            line: u32::try_from(right_base_line + rem).unwrap_or(0),
            reason: GapReason::Inserted,
        });
    }
    gaps
}
