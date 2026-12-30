//! Reads leading imports, blank-line groups, walls, comments, and names.

use std::{collections::BTreeSet, mem};

use kiban_syntax::{Node, Tree, lang::Language};

use super::{
    lang_parse::{build_go_entry, build_import_entry},
    model::{ImportEntry, ImportGroup, ImportRegion, ImportSpan, node_text},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BannerPolicy {
    DropBeforeFirst,
    KeepAsGroupBanner,
}

/// Reads the leading import run from a Tree-sitter tree.
#[must_use]
pub(super) fn extract_import_region(
    lang: Language,
    tree: &Tree,
    source: &str,
) -> Option<ImportRegion> {
    let line_ending = if source.contains("\r\n") { "\r\n" } else { "\n" };
    let root = tree.root_node();
    match lang {
        Language::TypeScript | Language::Tsx => {
            extract_top_level_region(lang, root, source, line_ending, is_ts_import, is_ts_prelude)
        }
        Language::Rust => extract_top_level_region(
            lang,
            root,
            source,
            line_ending,
            is_rust_import,
            is_rust_prelude,
        ),
        Language::Go => extract_go_region(root, source, line_ending),
        Language::Swift => extract_top_level_region(
            lang,
            root,
            source,
            line_ending,
            is_swift_import,
            is_no_prelude,
        ),
        Language::Luau => extract_top_level_region(
            lang,
            root,
            source,
            line_ending,
            is_luau_require,
            is_no_prelude,
        ),
        Language::Python | Language::Bash | Language::Nix | Language::Toml | Language::Yaml => None,
    }
}

/// Collects names used outside `import_span`, skipping comments and strings.
#[must_use]
pub(super) fn collect_used_identifiers(
    tree: &Tree,
    source: &str,
    import_span: (usize, usize),
) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    let bytes = source.as_bytes();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let node_syntax = node.kind();
        let in_import = node.start_byte() >= import_span.0 && node.end_byte() <= import_span.1;
        let skip_subtree = in_import || is_comment_node(node_syntax) || is_string_node(node_syntax);

        if !skip_subtree
            && node.child_count() == 0
            && is_ident_leaf(node_syntax)
            && let Ok(text) = node.utf8_text(bytes)
        {
            used.insert(text.to_owned());
        }

        if !skip_subtree && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return used;
            }
        }
    }
}

#[derive(Default)]
struct GroupAccumulator {
    groups: Vec<ImportGroup>,
    current_group: ImportGroup,
    pending_trivia: Vec<(usize, usize, String)>,
    region_start: Option<usize>,
    region_end: usize,
}

impl GroupAccumulator {
    fn seen_any(&self) -> bool {
        self.region_start.is_some()
    }

    fn flush_current_group(&mut self) {
        if !self.current_group.entries.is_empty() {
            self.groups.push(mem::take(&mut self.current_group));
        }
    }

    fn push_trivia(&mut self, node: Node<'_>, source: &str) {
        let text = node_text(node, source).trim().to_owned();
        self.pending_trivia
            .push((node.start_byte(), node.end_byte(), text));
    }

    fn prepare_span(
        &mut self,
        source: &str,
        node: Node<'_>,
        trailing_comment: Option<String>,
        trailing_end: Option<usize>,
    ) -> ImportSpan {
        let seen_any = self.seen_any();
        let banner_policy = if seen_any {
            BannerPolicy::KeepAsGroupBanner
        } else {
            BannerPolicy::DropBeforeFirst
        };
        let (attached, banners, attach_start) = split_pending_trivia(
            source,
            &self.pending_trivia,
            node.start_byte(),
            banner_policy,
        );
        self.pending_trivia.clear();

        if seen_any {
            let prev_end = self
                .current_group
                .entries
                .last()
                .map_or(self.region_end, |entry| entry.span.byte_end);
            let gap_end = banners
                .first()
                .map_or(attach_start, |(banner_start, _)| *banner_start);
            if has_blank_line_between(source, prev_end, gap_end) || !banners.is_empty() {
                self.flush_current_group();
                self.current_group
                    .banner_comments
                    .extend(banners.into_iter().map(|(_, text)| text));
            }
        }

        let entry_end = trailing_end.unwrap_or_else(|| node.end_byte());
        if self.region_start.is_none() {
            self.region_start = Some(attach_start);
        }
        self.region_end = entry_end;

        ImportSpan {
            byte_start: attach_start,
            byte_end: entry_end,
            leading_trivia: attached,
            trailing_comment,
        }
    }

    fn finish(
        mut self,
        lang: Language,
        source: &str,
        line_ending: &'static str,
        default_indent: &str,
    ) -> Option<ImportRegion> {
        self.flush_current_group();
        let start = self.region_start?;
        let line_start = find_line_start(source, start);
        let indent = source
            .get(line_start..start)
            .filter(|prefix| prefix.chars().all(|c| c == ' ' || c == '\t'))
            .unwrap_or(default_indent)
            .to_owned();
        Some(ImportRegion::new(
            lang,
            line_start,
            self.region_end,
            self.groups,
            line_ending,
            indent,
        ))
    }
}

fn extract_top_level_region(
    lang: Language,
    root: Node<'_>,
    source: &str,
    line_ending: &'static str,
    is_import: fn(Node<'_>, &str) -> bool,
    is_prelude: fn(Node<'_>, &str) -> bool,
) -> Option<ImportRegion> {
    let mut cursor = root.walk();
    let children: Vec<Node<'_>> = root.children(&mut cursor).collect();
    let mut acc = GroupAccumulator::default();
    let mut idx = 0usize;

    while let Some(&node) = children.get(idx) {
        if !acc.seen_any() && is_prelude(node, source) {
            acc.pending_trivia.clear();
            idx += 1;
            continue;
        }
        if is_attachable_trivia(lang, node) {
            acc.push_trivia(node, source);
            idx += 1;
            continue;
        }
        if !is_import(node, source) {
            return acc
                .seen_any()
                .then(|| acc.finish(lang, source, line_ending, ""))
                .flatten();
        }
        let (trailing, trailing_end, consumed) =
            peek_trailing_comment(&children, idx, node, source);
        let span = acc.prepare_span(source, node, trailing, trailing_end);
        acc.current_group
            .entries
            .push(build_import_entry(lang, node, source, span));
        idx += if consumed { 2 } else { 1 };
    }

    acc.finish(lang, source, line_ending, "")
}

fn extract_go_region(
    root: Node<'_>,
    source: &str,
    line_ending: &'static str,
) -> Option<ImportRegion> {
    let mut cursor = root.walk();
    let import_decl = root
        .children(&mut cursor)
        .find(|child| child.kind() == "import_declaration")?;
    let mut decl_cursor = import_decl.walk();
    let spec_list = import_decl
        .children(&mut decl_cursor)
        .find(|child| child.kind() == "import_spec_list")?;

    let mut list_cursor = spec_list.walk();
    let children: Vec<Node<'_>> = spec_list.children(&mut list_cursor).collect();
    let mut acc = GroupAccumulator::default();
    let mut idx = 0usize;

    while let Some(&node) = children.get(idx) {
        if is_comment_node(node.kind()) {
            acc.push_trivia(node, source);
            idx += 1;
            continue;
        }
        if node.kind() != "import_spec" {
            idx += 1;
            continue;
        }
        let (trailing, trailing_end, consumed) =
            peek_trailing_comment(&children, idx, node, source);
        let span = acc.prepare_span(source, node, trailing, trailing_end);
        acc.current_group
            .entries
            .push(build_go_entry(node, source, span));
        idx += if consumed { 2 } else { 1 };
    }

    acc.finish(Language::Go, source, line_ending, "\t")
}

fn is_ts_import(node: Node<'_>, _source: &str) -> bool {
    node.kind() == "import_statement"
}

fn is_ts_prelude(node: Node<'_>, source: &str) -> bool {
    node.kind() == "hash_bang_line"
        || (node.kind() == "expression_statement" && {
            let txt = node_text(node, source).trim();
            txt.starts_with(r#""use "#) || txt.starts_with("'use ")
        })
}

fn is_rust_import(node: Node<'_>, source: &str) -> bool {
    node.kind() == "use_declaration" && {
        let text = node_text(node, source).trim_start();
        !text.starts_with("pub ") && !text.starts_with("pub(")
    }
}

fn is_rust_prelude(node: Node<'_>, _source: &str) -> bool {
    matches!(node.kind(), "inner_attribute_item" | "shebang")
}

fn is_swift_import(node: Node<'_>, _source: &str) -> bool {
    node.kind() == "import_declaration"
}

fn is_luau_require(node: Node<'_>, source: &str) -> bool {
    matches!(
        node.kind(),
        "local_variable_declaration" | "variable_declaration" | "assignment_statement"
    ) && {
        let text = node_text(node, source).trim();
        text.starts_with("local ") && text.contains("require(")
    }
}

fn is_no_prelude(_node: Node<'_>, _source: &str) -> bool {
    false
}

fn peek_trailing_comment(
    children: &[Node<'_>],
    idx: usize,
    node: Node<'_>,
    source: &str,
) -> (Option<String>, Option<usize>, bool) {
    let Some(&next) = children.get(idx + 1) else {
        return (None, None, false);
    };
    if is_comment_node(next.kind()) && next.start_position().row == node.end_position().row {
        let text = node_text(next, source).trim().to_owned();
        (Some(text), Some(next.end_byte()), true)
    } else {
        (None, None, false)
    }
}

fn split_pending_trivia(
    source: &str,
    pending: &[(usize, usize, String)],
    node_start: usize,
    banner_policy: BannerPolicy,
) -> (Vec<String>, Vec<(usize, String)>, usize) {
    if pending.is_empty() {
        return (Vec::new(), Vec::new(), node_start);
    }
    let mut split_idx = pending.len();
    let mut next_start = node_start;
    for idx in (0..pending.len()).rev() {
        let Some(&(start, end, _)) = pending.get(idx) else {
            break;
        };
        if has_blank_line_between(source, end, next_start) {
            break;
        }
        split_idx = idx;
        next_start = start;
    }

    let attached: Vec<String> = pending
        .get(split_idx..)
        .unwrap_or(&[])
        .iter()
        .map(|(_, _, text)| text.clone())
        .collect();
    let banners: Vec<(usize, String)> = match banner_policy {
        BannerPolicy::KeepAsGroupBanner => pending
            .get(..split_idx)
            .unwrap_or(&[])
            .iter()
            .map(|(start, _, text)| (*start, text.clone()))
            .collect(),
        BannerPolicy::DropBeforeFirst => Vec::new(),
    };
    let attach_start = pending
        .get(split_idx)
        .map_or(node_start, |(start, _, _)| *start);
    (attached, banners, attach_start)
}

fn is_attachable_trivia(lang: Language, node: Node<'_>) -> bool {
    is_comment_node(node.kind()) || (lang == Language::Rust && node.kind() == "attribute_item")
}

fn is_comment_node(node_syntax: &str) -> bool {
    matches!(
        node_syntax,
        "comment" | "line_comment" | "block_comment" | "multiline_comment"
    )
}

fn is_string_node(node_syntax: &str) -> bool {
    matches!(
        node_syntax,
        "string"
            | "string_literal"
            | "raw_string_literal"
            | "template_string"
            | "interpreted_string_literal"
            | "raw_string"
    )
}

fn is_ident_leaf(node_syntax: &str) -> bool {
    matches!(
        node_syntax,
        "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
            | "jsx_identifier"
            | "simple_identifier"
            | "property_identifier"
    )
}

fn has_blank_line_between(source: &str, start: usize, end: usize) -> bool {
    let gap = source.get(start..end).unwrap_or("");
    gap.bytes().filter(|&b| b == b'\n').count() >= 2
}

fn find_line_start(source: &str, byte_pos: usize) -> usize {
    source
        .get(..byte_pos)
        .and_then(|prefix| prefix.rfind('\n'))
        .map_or(0, |nl| nl + 1)
}
