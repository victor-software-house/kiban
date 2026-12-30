//! Shared data model for extracted and organized import regions.

use kiban_syntax::{Node, lang::Language};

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
    pub(super) const fn new(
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

pub(super) fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.start_byte()..node.end_byte()).unwrap_or("")
}
