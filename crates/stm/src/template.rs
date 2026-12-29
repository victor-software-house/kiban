//! Template compiler, sigil rewriter, and index pre-filter.

#[cfg(test)]
mod tests;

use kiban_core::error::KibanError;
use kiban_index::{FileIndexEntry, IndexConfig};
use kiban_syntax::{
    Node, Parser,
    dynamic::DynamicGrammarRegistry,
    lang::{Language, LanguageId},
};

use crate::config::{StmConfig, VariadicBounds};

const SINGLE_PREFIX: &str = "__KIBAN_S_";
const VARIADIC_PREFIX: &str = "__KIBAN_V_";
const WILDCARD_IDENT: &str = "__KIBAN_WILD__";

/// One node in a compiled pattern tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternNode {
    /// Single slot (`$VAR`) matching one tree node.
    SingleSlot {
        /// Slot name without its sigil.
        name: String,
    },
    /// Wildcard (`$_`) matching any node with no binding.
    Wildcard,
    /// List slot (`$$$ARGS`) matching zero or more siblings.
    VariadicSlot {
        /// Slot name without its sigil.
        name: String,
        /// Count and greedy bounds.
        bounds: VariadicBounds,
    },
    /// Literal leaf token.
    Literal {
        /// Tree-sitter node kind name.
        node_name: String,
        /// Exact leaf text.
        text: String,
    },
    /// Branch node with ordered children.
    Branch {
        /// Tree-sitter node kind name.
        node_name: String,
        /// Ordered child nodes.
        children: Vec<Self>,
    },
}

/// Compiled syntax pattern ready for index checks and matching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledTemplate {
    /// Target language for this pattern (built-in or dynamic).
    pub lang: LanguageId,
    /// Raw source pattern text.
    pub raw_pattern: String,
    /// Root pattern node.
    pub root: PatternNode,
    /// Root Tree-sitter `kind_id` for fast file checks.
    pub root_kind_id: Option<u16>,
    /// Required literal tokens taken from non-slot leaves.
    pub required_literals: Vec<String>,
}

impl CompiledTemplate {
    /// Checks `entry` against required literals and `NodeKindsBitset`
    /// before walking its syntax tree.
    #[must_use]
    pub fn may_match_entry(&self, entry: &FileIndexEntry, index_cfg: &IndexConfig) -> bool {
        let kind_ok = self
            .root_kind_id
            .is_none_or(|kind_id| entry.node_ids.contains(kind_id));
        if entry.lang != self.lang || !kind_ok {
            return false;
        }
        let slab_cfg = index_cfg.slab_config();
        for lit in &self.required_literals {
            let in_slab = entry.slab.may_match_substring(lit, slab_cfg);
            let in_refs = entry.references.binary_search(lit).is_ok();
            let in_syms = entry.symbols.iter().any(|sym| sym.name == *lit);
            if !in_slab && !in_refs && !in_syms {
                return false;
            }
        }
        true
    }
}

/// Compiles `pattern` for `lang` with sigils and bounds from `config`.
///
/// # Errors
///
/// Returns [`KibanError`] when the grammar is unavailable or the pattern fails
/// to parse in `lang`.
pub fn compile_template(
    lang: Language,
    pattern: &str,
    config: &StmConfig,
    variadic_overrides: &[(String, VariadicBounds)],
) -> Result<CompiledTemplate, KibanError> {
    compile_template_with_registry(
        LanguageId::Builtin(lang),
        &DynamicGrammarRegistry::empty(),
        pattern,
        config,
        variadic_overrides,
    )
}

/// Compiles `pattern` for any built-in or dynamic [`LanguageId`] resolved
/// through `registry`.
///
/// # Errors
///
/// Returns [`KibanError`] when the grammar is unavailable or the pattern fails
/// to parse in `lang`.
pub fn compile_template_with_registry(
    lang: LanguageId,
    registry: &DynamicGrammarRegistry,
    pattern: &str,
    config: &StmConfig,
    variadic_overrides: &[(String, VariadicBounds)],
) -> Result<CompiledTemplate, KibanError> {
    let (single_sigil, variadic_sigil) = config.sigils_for_id(&lang);
    let rewritten = rewrite_sigils_to_placeholders(pattern, single_sigil, variadic_sigil);

    let mut parser = Parser::new();
    let grammar = registry
        .language_for_id(&lang)
        .ok_or_else(|| KibanError::grammar(lang.as_key(), "grammar not enabled"))?;
    parser
        .set_language(&grammar)
        .map_err(|err| KibanError::grammar(lang.as_key(), err))?;

    let (wrapped_src, tree, root_node_range) =
        parse_template_snippet(&mut parser, &lang, &rewritten)?;
    let root_node = locate_inner_root(tree.root_node(), root_node_range);

    let mut required_literals = Vec::new();
    let root = build_pattern_node(
        root_node,
        wrapped_src.as_bytes(),
        config,
        variadic_overrides,
        &mut required_literals,
    );
    required_literals.sort();
    required_literals.dedup();

    let root_kind_id = match &root {
        PatternNode::SingleSlot { name: _ }
        | PatternNode::Wildcard
        | PatternNode::VariadicSlot { name: _, bounds: _ } => None,
        PatternNode::Literal {
            node_name: _,
            text: _,
        }
        | PatternNode::Branch {
            node_name: _,
            children: _,
        } => Some(root_node.kind_id()),
    };

    Ok(CompiledTemplate {
        lang,
        raw_pattern: pattern.to_owned(),
        root,
        root_kind_id,
        required_literals,
    })
}

/// Wraps a snippet in a minimal valid host construct for `lang` when bare
/// parsing fails or produces errors.
pub(crate) fn wrap_snippet_for_lang(
    lang: &LanguageId,
    snippet: &str,
) -> Vec<(String, usize, usize)> {
    let mut attempts = Vec::new();
    let trimmed = snippet.trim();
    match lang.as_builtin() {
        Some(Language::Rust) => {
            let prefix = "fn __kiban_tpl__() { ";
            let suffix = "; }";
            let full = format!("{prefix}{trimmed}{suffix}");
            attempts.push((full, prefix.len(), prefix.len() + trimmed.len()));
            let prefix_no_semi = "fn __kiban_tpl__() { ";
            let suffix_no_semi = " }";
            let full2 = format!("{prefix_no_semi}{trimmed}{suffix_no_semi}");
            attempts.push((
                full2,
                prefix_no_semi.len(),
                prefix_no_semi.len() + trimmed.len(),
            ));
        }
        Some(Language::TypeScript | Language::Tsx) => {
            let prefix = "function __kiban_tpl__() { ";
            let suffix = "; }";
            let full = format!("{prefix}{trimmed}{suffix}");
            attempts.push((full, prefix.len(), prefix.len() + trimmed.len()));
        }
        Some(Language::Go) => {
            let prefix = "package p; func __kiban_tpl__() { _ = ";
            let suffix = " }";
            let full = format!("{prefix}{trimmed}{suffix}");
            attempts.push((full, prefix.len(), prefix.len() + trimmed.len()));
            let prefix_stmt = "package p; func __kiban_tpl__() { ";
            let full2 = format!("{prefix_stmt}{trimmed}{suffix}");
            attempts.push((full2, prefix_stmt.len(), prefix_stmt.len() + trimmed.len()));
        }
        Some(Language::Swift) => {
            let prefix = "func __kiban_tpl__() { ";
            let suffix = " }";
            let full = format!("{prefix}{trimmed}{suffix}");
            attempts.push((full, prefix.len(), prefix.len() + trimmed.len()));
        }
        Some(Language::Luau) => {
            let prefix = "local function __kiban_tpl__() return ";
            let suffix = " end";
            let full = format!("{prefix}{trimmed}{suffix}");
            attempts.push((full, prefix.len(), prefix.len() + trimmed.len()));
            let prefix2 = "local function __kiban_tpl__() ";
            let full2 = format!("{prefix2}{trimmed}{suffix}");
            attempts.push((full2, prefix2.len(), prefix2.len() + trimmed.len()));
        }
        Some(
            Language::Nix | Language::Bash | Language::Python | Language::Toml | Language::Yaml,
        )
        | None => {}
    }
    attempts.push((trimmed.to_owned(), 0, trimmed.len()));
    attempts
}

fn parse_template_snippet(
    parser: &mut Parser,
    lang: &LanguageId,
    rewritten: &str,
) -> Result<(String, kiban_syntax::Tree, (usize, usize)), KibanError> {
    // Prefer direct top-level parse if clean and non-empty.
    if let Some(direct) = parser.parse(rewritten, None)
        && !direct.root_node().has_error()
        && direct.root_node().named_child_count() == 1
    {
        return Ok((rewritten.to_owned(), direct, (0, rewritten.len())));
    }

    for (wrapped, start, end) in wrap_snippet_for_lang(lang, rewritten) {
        if let Some(tree) = parser.parse(&wrapped, None)
            && !tree.root_node().has_error()
        {
            return Ok((wrapped, tree, (start, end)));
        }
    }

    Err(KibanError::invalid_pattern(
        lang.as_key(),
        rewritten,
        "failed to parse template",
    ))
}

fn locate_inner_root(root: Node<'_>, range: (usize, usize)) -> Node<'_> {
    let (start, end) = range;
    if let Some(found) = root.named_descendant_for_byte_range(start, end) {
        // Peel trivial expression_statement / parent wrapper around the exact
        // span.
        let mut cur = found;
        while cur.named_child_count() == 1
            && let Some(only) = cur.named_child(0)
            && only.start_byte() >= start
            && only.end_byte() <= end
            && matches!(
                cur.kind(),
                "expression_statement" | "source_file" | "program" | "chunk" | "block"
            )
        {
            cur = only;
        }
        return cur;
    }
    root.named_child(0).unwrap_or(root)
}

fn build_pattern_node(
    node: Node<'_>,
    source: &[u8],
    config: &StmConfig,
    variadic_overrides: &[(String, VariadicBounds)],
    required_literals: &mut Vec<String>,
) -> PatternNode {
    let raw = source
        .get(node.start_byte()..node.end_byte())
        .and_then(|b| str::from_utf8(b).ok())
        .unwrap_or("");

    // Recognize placeholder identifiers even when wrapped in a single-child
    // expr.
    parse_placeholder_slot(raw, config, variadic_overrides).unwrap_or_else(|| {
        if node.child_count() == 0 {
            let node_name = node.kind().to_owned();
            if is_indexable_literal(&node_name, raw) {
                required_literals.push(raw.to_owned());
            }
            PatternNode::Literal {
                node_name,
                text: raw.to_owned(),
            }
        } else {
            let mut children = Vec::new();
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.is_extra() {
                    continue;
                }
                let child_raw = source
                    .get(child.start_byte()..child.end_byte())
                    .and_then(|b| str::from_utf8(b).ok())
                    .unwrap_or("");
                // Skip trivial punctuation delimiters inside lists so variadic
                // slots match across comma-separated arguments and statements
                // seamlessly.
                if !child.is_named() && is_list_punctuation(child_raw) {
                    continue;
                }
                children.push(build_pattern_node(
                    child,
                    source,
                    config,
                    variadic_overrides,
                    required_literals,
                ));
            }

            PatternNode::Branch {
                node_name: node.kind().to_owned(),
                children,
            }
        }
    })
}

fn parse_placeholder_slot(
    raw: &str,
    config: &StmConfig,
    variadic_overrides: &[(String, VariadicBounds)],
) -> Option<PatternNode> {
    let trimmed = raw.trim();
    (trimmed == WILDCARD_IDENT)
        .then_some(PatternNode::Wildcard)
        .or_else(|| {
            let name = trimmed
                .strip_prefix(VARIADIC_PREFIX)?
                .strip_suffix("__")
                .filter(|name| is_valid_slot_name(name))?;
            let bounds = variadic_overrides
                .iter()
                .find(|(n, _)| n == name)
                .map_or_else(
                    || VariadicBounds {
                        greedy: config.default_greedy,
                        ..VariadicBounds::default()
                    },
                    |(_, b)| *b,
                );
            Some(PatternNode::VariadicSlot {
                name: name.to_owned(),
                bounds,
            })
        })
        .or_else(|| {
            let name = trimmed
                .strip_prefix(SINGLE_PREFIX)?
                .strip_suffix("__")
                .filter(|name| is_valid_slot_name(name))?;
            Some(PatternNode::SingleSlot {
                name: name.to_owned(),
            })
        })
}

fn is_valid_slot_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("__")
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn rewrite_sigils_to_placeholders(
    pattern: &str,
    single_sigil: &str,
    variadic_sigil: &str,
) -> String {
    let mut out = String::with_capacity(pattern.len() + 32);
    let bytes = pattern.as_bytes();
    let mut idx = 0usize;

    while idx < bytes.len() {
        let rest = pattern.get(idx..).unwrap_or("");
        if rest.starts_with(variadic_sigil) {
            let after = idx + variadic_sigil.len();
            let name_len = scan_slot_name(bytes, after);
            if name_len > 0 {
                let name = pattern.get(after..after + name_len).unwrap_or("");
                out.push_str(VARIADIC_PREFIX);
                out.push_str(name);
                out.push_str("__");
                idx = after + name_len;
                continue;
            }
        }
        if rest.starts_with(single_sigil) {
            let after = idx + single_sigil.len();
            if pattern.get(after..).is_some_and(|s| s.starts_with('_'))
                && !bytes
                    .get(after + 1)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                out.push_str(WILDCARD_IDENT);
                idx = after + 1;
                continue;
            }
            let name_len = scan_slot_name(bytes, after);
            if name_len > 0 {
                let name = pattern.get(after..after + name_len).unwrap_or("");
                out.push_str(SINGLE_PREFIX);
                out.push_str(name);
                out.push_str("__");
                idx = after + name_len;
                continue;
            }
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn scan_slot_name(bytes: &[u8], start: usize) -> usize {
    if !bytes
        .get(start)
        .is_some_and(|b| b.is_ascii_uppercase() || *b == b'_')
    {
        return 0;
    }
    let mut len = 1usize;
    while let Some(&b) = bytes.get(start + len) {
        if b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' {
            len += 1;
        } else {
            break;
        }
    }
    len
}

fn is_indexable_literal(kind: &str, text: &str) -> bool {
    text.len() >= 3
        && matches!(
            kind,
            "identifier" | "type_identifier" | "field_identifier" | "property_identifier"
        )
}

pub(crate) fn is_list_punctuation(raw: &str) -> bool {
    matches!(raw, "," | ";" | "(" | ")" | "{" | "}" | "[" | "]")
}
