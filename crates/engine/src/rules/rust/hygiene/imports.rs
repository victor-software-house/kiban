//! Native `rust/no-repeated-use-prefix` rule for Rust `use` lines and lists.

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::{diagnostic::Diagnostic, plan::Severity};
use kiban_syntax::Node;

use super::{emit_diag, first_code_child};

pub(super) const NO_REPEATED_USE_PREFIX_RULE: &str = "rust/no-repeated-use-prefix";

const REPEATED_USE_MSG: &str =
    "merge sibling `use` paths sharing a common prefix into nested `{...}` imports";
const REPEATED_USE_NOTE: &str = r#"Nest shared prefixes with curly braces (matching `imports_granularity = "Crate"`) or run `cargo +nightly fmt`."#;

enum UseListEntry<'a> {
    PlainIdent(&'a str),
    AliasedIdent(&'a str),
    Scoped(&'a str),
}

pub(super) fn check_no_repeated_use_decl(
    severity: Severity,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let Some(root) = is_unannotated_use(node)
        .then(|| use_decl_root(node, source))
        .flatten()
    else {
        return;
    };
    let vis = use_decl_visibility(node, source);
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() != "use_declaration" {
            break;
        }
        if is_unannotated_use(sib)
            && use_decl_visibility(sib, source) == vis
            && use_decl_root(sib, source) == Some(root)
        {
            emit_diag(
                path,
                node,
                NO_REPEATED_USE_PREFIX_RULE,
                severity,
                REPEATED_USE_MSG,
                REPEATED_USE_NOTE,
                out,
            );
            return;
        }
        prev = sib.prev_sibling();
    }
}

pub(super) fn check_no_repeated_use_list(
    severity: Severity,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
) {
    let mut cursor = node.walk();
    let entries: Vec<(Node<'_>, UseListEntry<'_>)> = node
        .named_children(&mut cursor)
        .filter_map(|child| classify_use_list_entry(child, source).map(|entry| (child, entry)))
        .collect();
    let mut last_plain: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, (_, entry)) in entries.iter().enumerate() {
        if let UseListEntry::PlainIdent(seg) = entry {
            last_plain.insert(*seg, idx);
        }
    }
    let mut seen_earlier: BTreeSet<&str> = BTreeSet::new();
    for (idx, (entry_node, entry)) in entries.into_iter().enumerate() {
        match entry {
            UseListEntry::Scoped(seg) => {
                let repeated_earlier = !seen_earlier.insert(seg);
                let repeated_later_plain = last_plain.get(seg).is_some_and(|&pos| pos > idx);
                if repeated_earlier || repeated_later_plain {
                    emit_diag(
                        path,
                        entry_node,
                        NO_REPEATED_USE_PREFIX_RULE,
                        severity,
                        REPEATED_USE_MSG,
                        REPEATED_USE_NOTE,
                        out,
                    );
                }
            }
            UseListEntry::PlainIdent(seg) | UseListEntry::AliasedIdent(seg) => {
                seen_earlier.insert(seg);
            }
        }
    }
}

fn classify_use_list_entry<'a>(entry: Node<'_>, source: &'a [u8]) -> Option<UseListEntry<'a>> {
    match entry.kind() {
        "identifier" => entry
            .utf8_text(source)
            .ok()
            .map(|text| UseListEntry::PlainIdent(text.trim())),
        "scoped_identifier" | "scoped_use_list" => {
            leftmost_path_ident(entry, source).map(UseListEntry::Scoped)
        }
        "use_as_clause" => entry
            .child_by_field_name("path")
            .and_then(|path| match path.kind() {
                "scoped_identifier" => leftmost_path_ident(path, source).map(UseListEntry::Scoped),
                "identifier" => path
                    .utf8_text(source)
                    .ok()
                    .map(|text| UseListEntry::AliasedIdent(text.trim())),
                _ => None,
            }),
        _ => None,
    }
}

fn leftmost_path_ident<'a>(mut cur: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    while matches!(
        cur.kind(),
        "scoped_identifier" | "scoped_use_list" | "use_as_clause"
    ) {
        let prefix = cur.child_by_field_name("path")?;
        cur = prefix;
    }
    (cur.kind() == "identifier")
        .then(|| cur.utf8_text(source).ok().map(str::trim))
        .flatten()
}

fn is_unannotated_use(node: Node<'_>) -> bool {
    !node.prev_sibling().is_some_and(|prev| {
        matches!(
            prev.kind(),
            "attribute_item" | "line_comment" | "block_comment"
        )
    })
}

fn use_decl_visibility<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")
        .and_then(|vis| vis.utf8_text(source).ok())
        .map(str::trim)
}

fn use_decl_root<'a>(node: Node<'_>, source: &'a [u8]) -> Option<&'a str> {
    let mut cur = node.child_by_field_name("argument")?;
    loop {
        match cur.kind() {
            "crate" | "super" | "self" | "identifier" => {
                return cur.utf8_text(source).ok().map(str::trim);
            }
            "scoped_identifier" | "scoped_use_list" | "use_as_clause" => {
                cur = cur
                    .child_by_field_name("path")
                    .or_else(|| cur.child_by_field_name("name"))?;
            }
            "use_wildcard" => cur = first_code_child(cur)?,
            _ => return None,
        }
    }
}
