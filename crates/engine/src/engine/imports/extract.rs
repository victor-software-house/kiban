//! Reads leading imports, blank-line groups, walls, comments, and names.

use std::{collections::BTreeSet, mem};

use kiban_syntax::{Node, Tree, lang::Language};

use super::lang_parse::{build_go_entry, build_import_entry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BannerPolicy {
    DropBeforeFirst,
    KeepAsGroupBanner,
}

/// Module kind matched by `"rules"` group lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportOrigin {
    /// Standard library (`std`, `core`, `node:*`, Go stdlib).
    Stdlib,
    /// External package.
    External,
    /// Workspace or crate path (`crate::*`, scoped alias).
    Workspace,
    /// Relative path (`./*`, `../*`, `self::*`, `super::*`).
    Relative,
}

/// Syntax flags kept when writing TypeScript imports back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsStatementSyntax {
    /// True for `import type ...`.
    pub type_only: bool,
    /// Quote char (`'` or `"`).
    pub quote: char,
    /// True if the line ended with `;`.
    pub has_semicolon: bool,
}

/// Byte bounds and comments for one import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSpan {
    /// Start byte including comments right above the import.
    pub byte_start: usize,
    /// End byte including inline comment, without the newline.
    pub byte_end: usize,
    /// Leading comments or attributes right above this import.
    pub leading_trivia: Vec<String>,
    /// Inline comment at the end of this line.
    pub trailing_comment: Option<String>,
}

/// One named item inside TypeScript `import { ... } from "..."`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsSpecifier {
    /// True for inline `type Foo`.
    pub type_only: bool,
    /// Exported name.
    pub imported: String,
    /// Local alias (`as Bar`).
    pub local: Option<String>,
}

impl TsSpecifier {
    /// Local name bound in file scope.
    #[must_use]
    pub fn local_name(&self) -> &str {
        self.local.as_deref().unwrap_or(self.imported.as_str())
    }

    /// Sort key for items inside braces.
    #[must_use]
    pub fn sort_key(&self) -> &str {
        self.imported.as_str()
    }

    /// Writes this item back as TypeScript syntax.
    #[must_use]
    pub fn render(&self) -> String {
        let prefix = if self.type_only { "type " } else { "" };
        match &self.local {
            Some(alias) if alias != &self.imported => {
                format!("{prefix}{} as {alias}", self.imported)
            }
            _ => format!("{prefix}{}", self.imported),
        }
    }
}

/// Parsed binding layout for merging and unused checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportBindings {
    /// TypeScript / TSX import with parsed parts.
    TypeScript {
        /// Saved syntax flags (type-only, quote, semicolon).
        syntax: TsStatementSyntax,
        /// Optional default name.
        default_binding: Option<String>,
        /// Optional namespace name (`* as ns`).
        namespace_binding: Option<String>,
        /// Named items inside `{ ... }`.
        named: Vec<TsSpecifier>,
    },
    /// Simple Rust `use` line (`use prefix::leaf;` or `use prefix::{a, b};`).
    RustUse {
        /// Visibility text (empty for private `use`).
        visibility: String,
        /// Parent path prefix (for example `std::collections`).
        prefix: String,
        /// Leaf names under `prefix`.
        members: Vec<String>,
        /// True if safe to merge with lines sharing `prefix`.
        mergeable: bool,
    },
    /// Opaque line (Go, Swift, Luau, side-effect, or complex syntax).
    Opaque {
        /// Local names bound by this line.
        bound_names: Vec<String>,
    },
}

/// One import line with its comments and parsed fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportEntry {
    /// Byte span and attached comments.
    pub span: ImportSpan,
    /// Raw import text without leading or trailing comments.
    pub statement_text: String,
    /// Module path used for sorting and grouping.
    pub module_path: String,
    /// Kind used for `"rules"` group matching.
    pub origin: ImportOrigin,
    /// True if this is a side-effect wall.
    pub is_side_effect: bool,
    /// Parsed bindings for merging and unused checks.
    pub bindings: ImportBindings,
}

impl ImportEntry {
    /// Writes this entry with its leading and trailing comments.
    #[must_use]
    pub fn render(&self, indent: &str, line_ending: &str) -> String {
        let mut lines: Vec<String> = self
            .span
            .leading_trivia
            .iter()
            .map(|line| format!("{indent}{line}"))
            .collect();
        let mut stmt = format!("{indent}{}", self.statement_text);
        if let Some(comment) = &self.span.trailing_comment {
            stmt.push(' ');
            stmt.push_str(comment);
        }
        lines.push(stmt);
        lines.join(line_ending)
    }
}

/// One blank-line import group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportGroup {
    /// Banner comments pinned at the top of this group.
    pub banner_comments: Vec<String>,
    /// Imports in this group.
    pub entries: Vec<ImportEntry>,
}

/// Leading import block read from a file's syntax tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRegion {
    /// File language.
    pub lang: Language,
    /// Start byte of the first import or its comments.
    pub byte_start: usize,
    /// End byte of the last import or its trailing comment.
    pub byte_end: usize,
    /// Blank-line groups in source order.
    pub groups: Vec<ImportGroup>,
    /// Line ending (`"\n"` or `"\r\n"`).
    pub line_ending: &'static str,
    /// Indent inside grouped blocks.
    pub indent: String,
}

impl ImportRegion {
    const fn new(
        lang: Language,
        byte_start: usize,
        byte_end: usize,
        groups: Vec<ImportGroup>,
        line_ending: &'static str,
        indent: String,
    ) -> Self {
        Self {
            lang,
            byte_start,
            byte_end,
            groups,
            line_ending,
            indent,
        }
    }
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

pub(super) fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.start_byte()..node.end_byte()).unwrap_or("")
}
